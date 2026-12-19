//! The in-process full-text item/recipe/NPC search index (tantivy) behind
//! `/api/v1/search`.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, OnceLock};
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, BoostQuery, Occur, Query, QueryParser, TermQuery};
use tantivy::schema::{IndexRecordOption, STORED, Schema, Term, TextOptions, Value};
use tantivy::tokenizer::{
    AsciiFoldingFilter, LowerCaser, NgramTokenizer, RemoveLongFilter, SimpleTokenizer, Stemmer,
    TextAnalyzer, Token, TokenFilter, TokenStream, Tokenizer,
};
use tantivy::{Index, IndexReader, ReloadPolicy, doc};
use tracing::{error, info, warn};
use ultros_api_types::search::SearchResult;
use ultros_game_sources::{
    ScripType, VentureReward, exchange_currencies, npc_zone, scrip_item, scrip_turn_ins, shop_npcs,
    venture_rewards,
};
use xiv_gen::{
    ClassJobId, Data, ItemId, ItemSearchCategoryId, ItemUiCategoryId, Language, Recipe, RecipeId,
    RecipeLevelTableId,
};

const LOCALE_COUNT: usize = 7;

#[derive(Clone)]
pub struct SearchService {
    inner: Arc<SearchServiceInner>,
}

struct SearchServiceInner {
    locales: [OnceLock<Option<LocaleIndex>>; LOCALE_COUNT],
}

struct LocaleIndex {
    reader: IndexReader,
    exact_parser: QueryParser,
    fuzzy_parser: Option<QueryParser>,
    cjk_analyzer: Option<TextAnalyzer>,
    title_field: tantivy::schema::Field,
    type_field: tantivy::schema::Field,
    url_field: tantivy::schema::Field,
    icon_id_field: tantivy::schema::Field,
    category_field: tantivy::schema::Field,
    display_category_field: tantivy::schema::Field,
}

fn language_index(lang: Language) -> usize {
    match lang {
        Language::En => 0,
        Language::Ja => 1,
        Language::De => 2,
        Language::Fr => 3,
        Language::Cn => 4,
        Language::Ko => 5,
        Language::Tc => 6,
    }
}

/// Parses an ISO/Ultros language query parameter (`en`, `ja`, `de`, `fr`, `cn`,
/// `ko`, `tc`, ASCII case-insensitively) into a [`Language`], returning `None`
/// for unknown codes.
pub fn language_from_code(code: &str) -> Option<Language> {
    if code.eq_ignore_ascii_case("en") {
        Some(Language::En)
    } else if code.eq_ignore_ascii_case("ja") {
        Some(Language::Ja)
    } else if code.eq_ignore_ascii_case("de") {
        Some(Language::De)
    } else if code.eq_ignore_ascii_case("fr") {
        Some(Language::Fr)
    } else if code.eq_ignore_ascii_case("cn") {
        Some(Language::Cn)
    } else if code.eq_ignore_ascii_case("ko") {
        Some(Language::Ko)
    } else if code.eq_ignore_ascii_case("tc") {
        Some(Language::Tc)
    } else {
        None
    }
}

fn is_cjk(lang: Language) -> bool {
    matches!(
        lang,
        Language::Ja | Language::Cn | Language::Tc | Language::Ko
    )
}

fn tokenizer_name(lang: Language) -> &'static str {
    match lang {
        Language::En => "ultros_en",
        Language::De => "ultros_de",
        Language::Fr => "ultros_fr",
        Language::Ja | Language::Cn | Language::Tc | Language::Ko => "ultros_cjk_ngram",
    }
}

/// Documents scored before weighting. The user sees the best
/// [`DEFAULT_SEARCH_LIMIT`] (or caller-requested `limit`) of the weighted list,
/// so this has to be wide enough that an item demoted below a recipe by the raw
/// scores can still climb back.
const SEARCH_CANDIDATES: usize = 60;

/// Default number of results returned to the search box.
pub const DEFAULT_SEARCH_LIMIT: usize = 10;

#[cfg(test)]
const SEARCH_RESULTS: usize = DEFAULT_SEARCH_LIMIT;

/// Boost on the `kind` field in the exact parser. Recall only: it keeps a
/// query like "bastard sword recipe" from treating "recipe" as a dead word,
/// so the recipe document stays inside the [`SEARCH_CANDIDATES`] window. The
/// ordering itself is decided in [`rank`] — a BM25 boost on a term shared by
/// ten thousand documents can never outscore a rare title term, however
/// large it is made.
const KIND_BOOST: f32 = 1.0;

/// Multiplier for a type the query names ("… recipe", "… venture"). Above
/// the item page's 1.0, so naming the type lifts it over an equally good
/// item match; below 2.0, so a much better title match still wins.
const NUDGE_WEIGHT: f32 = 1.5;

/// Words that name a result type. Indexed in the `kind` field for recall and
/// matched against the query in [`rank`] so that typing one of them ("iron
/// ingot recipe", "aldgoat skin venture") lifts that type — a nudge, not a
/// filter.
fn kind_terms(result_type: &str) -> &'static str {
    match result_type {
        "item" => "item",
        "category" => "category",
        "job equipment" => "job gear equipment",
        "currency" => "currency exchange",
        "recipe" => "recipe craft crafting",
        "venture" => "venture retainer",
        "npc" => "npc vendor shop merchant",
        "scrip source" => "scrip collectable turnin",
        _ => "",
    }
}

/// Score multiplier applied to a result by its type.
///
/// Every craftable item is indexed twice: once as its item page, once as its
/// recipe (issue #1384). For a marketable item the item page is what people
/// mean, so a recipe never outranks an equally good item match — the two
/// documents share a title and therefore score alike, and any multiplier below
/// 1.0 settles the tie in the item's favour.
///
/// How far below 1.0 is a real trade-off, measured against the embedded game
/// data: the demotion has to be gentle enough that a recipe still survives the
/// ten-row list when its result has no item page at all. At 0.8 every one of
/// the 1851 untradeable craft results is reachable by typing its name, while a
/// generic one-word query ("ingot", "ring") still fills ~93% of its rows with
/// items. Demoting harder buries the untradeable crafts this exists for: at
/// 0.5, 36 of them fell off the list entirely.
///
/// Ventures and scrip turn-ins always share their title with an item and/or
/// recipe document, so they sit below both by default; NPC names almost never
/// collide with item names, so there is nothing to demote them against.
/// Naming the type in the query lifts it back up — see [`kind_terms`].
fn type_weight(result_type: &str) -> f32 {
    match result_type {
        "recipe" => 0.8,
        "scrip source" => 0.75,
        "venture" => 0.7,
        _ => 1.0,
    }
}

#[inline]
fn strip_trailing_s(word: &str) -> &str {
    word.trim_end_matches(['s', 'S'])
}

/// Does a query word name this type? Plural-insensitive and ASCII
/// case-insensitive so "ventures", "Recipes", and "RECIPES" count too,
/// comparing `&str` slices directly with zero heap allocations.
fn query_names_type(query: &str, result_type: &str) -> bool {
    let terms = kind_terms(result_type);
    if terms.is_empty() {
        return false;
    }
    query.split_whitespace().any(|word| {
        let singular_word = strip_trailing_s(word);
        terms
            .split(' ')
            .any(|term| strip_trailing_s(term).eq_ignore_ascii_case(singular_word))
    })
}

/// Applies [`type_weight`] — or [`NUDGE_WEIGHT`] for a type the query names —
/// to raw tantivy scores and keeps the best `limit` results.
///
/// `query` is the plain-text form the index was searched with (see
/// [`plain_text_query`]). The sort is stable, so results that weigh the same
/// stay in the order tantivy ranked them.
fn rank_with_limit(mut results: Vec<SearchResult>, query: &str, limit: usize) -> Vec<SearchResult> {
    for result in &mut results {
        result.score *= if query_names_type(query, &result.result_type) {
            NUDGE_WEIGHT
        } else {
            type_weight(&result.result_type)
        };
    }
    results.sort_by(|a, b| b.score.total_cmp(&a.score));
    results.truncate(limit);
    results
}

#[cfg(test)]
fn rank(results: Vec<SearchResult>, query: &str) -> Vec<SearchResult> {
    rank_with_limit(results, query, DEFAULT_SEARCH_LIMIT)
}

/// Row id of the carpenter `ClassJob`, the first of the eight Disciples of the
/// Hand.
fn carpenter_row(data: &Data) -> Option<i32> {
    data.class_jobs
        .iter()
        .find(|(_, job)| job.abbreviation == "CRP")
        .map(|(id, _)| id.0)
}

/// Crafter and level shown under a recipe result, e.g. `CRP Lv. 60` — the
/// shape the recipe planner puts under its own title. The abbreviation rather
/// than `ClassJob::name`, which the game data stores lowercase ("carpenter").
///
/// `Recipe::craft_type` is a row index into the `CraftType` sheet, which
/// xiv-gen doesn't load. The eight crafter `ClassJob` rows are consecutive
/// from carpenter in the same order, which the recipe analyzer pins against
/// real game data in `craft_type_acronyms_match_the_crafter_class_jobs`.
fn recipe_label(data: &Data, carpenter: Option<i32>, recipe: &Recipe) -> String {
    let job = carpenter
        .filter(|_| (0..8).contains(&recipe.craft_type))
        .and_then(|carpenter| {
            data.class_jobs
                .get(&ClassJobId(carpenter + recipe.craft_type))
        })
        .map(|job| job.abbreviation.as_str())
        .filter(|abbreviation| !abbreviation.is_empty())
        .unwrap_or("Recipe");
    match data
        .recipe_level_tables
        .get(&RecipeLevelTableId(recipe.recipe_level_table))
        .map(|level| level.class_job_level)
    {
        Some(level) if level > 0 => format!("{job} Lv. {level}"),
        _ => job.to_string(),
    }
}

/// `ENpcResident.Singular` stores generic vendors lowercase ("merchant &
/// mender") and named ones as written. Capitalise the first letter of each
/// whitespace-separated word and leave everything else alone, so names with
/// internal capitals or apostrophes come through untouched.
fn title_case(name: &str) -> String {
    name.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `MIN Lv. 30` — the job category and retainer level under a venture result.
fn venture_label(data: &Data, reward: &VentureReward) -> String {
    let job = data
        .class_job_categorys
        .get(&reward.class_job_category)
        .map(|c| c.name.as_str())
        .filter(|name| !name.is_empty());
    match job {
        Some(job) => format!("{job} Lv. {}", reward.level),
        None => format!("Lv. {}", reward.level),
    }
}

/// Reduces what the user typed to the plain text the index was built from.
///
/// The search box is an item-name search, not a query language, so `Lover's`
/// has to find "Courtly Lover's Scepter". tantivy's `QueryParser` gives `'`,
/// `"`, `:`, `(`, `^`, `*`, `[` and the uppercase words `AND`/`OR`/`NOT`/`IN`
/// a meaning of their own, and an unbalanced quote is a hard parse error that
/// `search` turns into zero results (issue #1298).
///
/// Titles were indexed with `en_stem`, whose `SimpleTokenizer` splits on every
/// non-alphanumeric char and then lowercases, so applying the same two rules
/// here yields exactly the tokens the index holds while leaving the parser
/// nothing to misread.
fn plain_text_query(query: &str) -> String {
    query
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect()
}

/// Token filter that runs Tantivy's [`NgramTokenizer`] over each token emitted
/// by an upstream tokenizer (e.g. `SimpleTokenizer -> LowerCaser ->
/// AsciiFoldingFilter`). Splitting on whitespace/punctuation first keeps spaces,
/// parentheses, and middle dots (`・`) out of CJK n-grams and avoids inflating
/// field lengths on short names like `"侍 (SAM)"`.
#[derive(Clone)]
struct NgramTokenFilter {
    ngram: NgramTokenizer,
}

impl NgramTokenFilter {
    fn new(min_gram: usize, max_gram: usize) -> tantivy::Result<Self> {
        Ok(Self {
            ngram: NgramTokenizer::new(min_gram, max_gram, false)?,
        })
    }
}

impl TokenFilter for NgramTokenFilter {
    type Tokenizer<T: Tokenizer> = NgramTokenFilterWrapper<T>;

    fn transform<T: Tokenizer>(self, tokenizer: T) -> Self::Tokenizer<T> {
        NgramTokenFilterWrapper {
            inner: tokenizer,
            ngram: self.ngram,
            buffer: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct NgramTokenFilterWrapper<T> {
    inner: T,
    ngram: NgramTokenizer,
    buffer: Vec<Token>,
}

impl<T: Tokenizer> Tokenizer for NgramTokenFilterWrapper<T> {
    type TokenStream<'a> = NgramTokenFilterStream<'a, T::TokenStream<'a>>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        self.buffer.clear();
        NgramTokenFilterStream {
            tail: self.inner.token_stream(text),
            ngram: &mut self.ngram,
            buffer: &mut self.buffer,
            index: 0,
        }
    }
}

struct NgramTokenFilterStream<'a, T> {
    tail: T,
    ngram: &'a mut NgramTokenizer,
    buffer: &'a mut Vec<Token>,
    index: usize,
}

impl<T: TokenStream> TokenStream for NgramTokenFilterStream<'_, T> {
    fn advance(&mut self) -> bool {
        if self.index + 1 < self.buffer.len() {
            self.index += 1;
            return true;
        }
        loop {
            if !self.tail.advance() {
                self.buffer.clear();
                self.index = 0;
                return false;
            }
            self.buffer.clear();
            self.index = 0;
            let upstream = self.tail.token();
            if upstream.text.is_ascii() {
                // Keep pure-ASCII tokens (like job acronyms "SAM"/"PLD" or "G8")
                // intact instead of shattering them into 1-2 char n-grams that
                // bloat field norms on short CJK names such as "侍 (SAM)" or
                // "武士 (SAM)".
                let mut tok = upstream.clone();
                tok.position = 0;
                self.buffer.push(tok);
                return true;
            }
            let base_offset = upstream.offset_from;
            let mut stream = self.ngram.token_stream(&upstream.text);
            while stream.advance() {
                let mut tok = stream.token().clone();
                tok.position = 0;
                tok.offset_from += base_offset;
                tok.offset_to += base_offset;
                self.buffer.push(tok);
            }
            if !self.buffer.is_empty() {
                return true;
            }
        }
    }

    fn token(&self) -> &Token {
        &self.buffer[self.index]
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.buffer[self.index]
    }
}

fn build_locale_index(lang: Language) -> anyhow::Result<LocaleIndex> {
    let tok_name = tokenizer_name(lang);
    let mut schema_builder = Schema::builder();

    let title_options = TextOptions::default()
        .set_indexing_options(
            tantivy::schema::TextFieldIndexing::default()
                .set_tokenizer(tok_name)
                .set_index_option(IndexRecordOption::WithFreqsAndPositions),
        )
        .set_stored();

    let title_field = schema_builder.add_text_field("title", title_options.clone());
    let type_field = schema_builder.add_text_field("type", STORED);
    let url_field = schema_builder.add_text_field("url", STORED);
    let icon_id_field = schema_builder.add_i64_field("icon_id", STORED);
    // Category field uses same options as title for searchability
    let category_field = schema_builder.add_text_field("category", title_options);
    // Shown under the title, never searched. A recipe's crafter lives here
    // rather than in `category` so that "carpenter" keeps returning the
    // carpenter gear page instead of a thousand carpenter recipes.
    let display_category_field = schema_builder.add_text_field("display_category", STORED);
    // Type words ("recipe", "venture", "vendor"), searchable only, so a
    // query naming a type gives that type's document one more matched
    // term. See `kind_terms`.
    let kind_options = TextOptions::default().set_indexing_options(
        tantivy::schema::TextFieldIndexing::default()
            .set_tokenizer("en_stem")
            .set_index_option(IndexRecordOption::WithFreqs),
    );
    let kind_field = schema_builder.add_text_field("kind", kind_options);

    let schema = schema_builder.build();
    let index = Index::create_in_ram(schema);

    let cjk_analyzer = match lang {
        Language::Ja | Language::Cn | Language::Tc | Language::Ko => {
            let analyzer = TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(LowerCaser)
                .filter(AsciiFoldingFilter)
                .filter(NgramTokenFilter::new(1, 2)?)
                .build();
            index.tokenizers().register(tok_name, analyzer.clone());
            Some(analyzer)
        }
        Language::De => {
            let analyzer = TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(RemoveLongFilter::limit(40))
                .filter(LowerCaser)
                .filter(AsciiFoldingFilter)
                .filter(Stemmer::new(tantivy::tokenizer::Language::German))
                .build();
            index.tokenizers().register(tok_name, analyzer);
            None
        }
        Language::Fr => {
            let analyzer = TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(RemoveLongFilter::limit(40))
                .filter(LowerCaser)
                .filter(AsciiFoldingFilter)
                .filter(Stemmer::new(tantivy::tokenizer::Language::French))
                .build();
            index.tokenizers().register(tok_name, analyzer);
            None
        }
        Language::En => {
            let analyzer = TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(RemoveLongFilter::limit(40))
                .filter(LowerCaser)
                .filter(AsciiFoldingFilter)
                .filter(Stemmer::new(tantivy::tokenizer::Language::English))
                .build();
            index.tokenizers().register(tok_name, analyzer);
            None
        }
    };

    let mut index_writer = index.writer_with_num_threads(1, 20_000_000)?;

    let en_data = xiv_gen_db::data_for(Language::En);
    let data = xiv_gen_db::data_for(lang);

    // Index Items
    for (id, item) in &data.items {
        if item.item_search_category > 0 && !item.name.is_empty() {
            let category_name = data
                .item_search_categorys
                .get(&ItemSearchCategoryId(item.item_search_category))
                .map(|c| c.name.as_str())
                .unwrap_or("");

            index_writer.add_document(doc!(
                title_field => item.name.as_str(),
                type_field => "item",
                url_field => format!("/item/{}", id.0),
                icon_id_field => id.0 as i64, // Use Item ID for image lookup
                category_field => category_name,
                display_category_field => category_name,
                kind_field => kind_terms("item"),
            ))?;
        }
    }

    // Index Categories
    for cat in data.item_search_categorys.values() {
        if cat.name.is_empty() {
            continue;
        }
        index_writer.add_document(doc!(
            title_field => cat.name.as_str(),
            type_field => "category",
            // Keyed by numeric id so the route resolves identically across
            // every locale. See `resolve_category_param` in `item_explorer.rs`.
            url_field => format!("/items/category/{}", cat.key_id.0),
            icon_id_field => 0i64,
            category_field => "",
            display_category_field => "",
            kind_field => kind_terms("category"),
        ))?;
    }

    // Index Jobs
    for job in data.class_jobs.values() {
        if job.job_index > 0 || job.doh_dol_job_index >= 0 {
            if job.name.is_empty() && job.abbreviation.is_empty() {
                continue;
            }
            let name = if job.abbreviation.is_empty() || job.abbreviation == job.name {
                job.name.to_string()
            } else {
                format!("{} ({})", job.name, job.abbreviation)
            };
            // Always emit the canonical English job abbreviation in the route
            // so `/items/jobset/{abbr}` resolves identically across SSR and
            // every client locale.
            let canonical_abbr = en_data
                .class_jobs
                .get(&job.key_id)
                .map(|en_job| en_job.abbreviation.as_str())
                .filter(|abbr| !abbr.is_empty())
                .or_else(|| (!job.abbreviation.is_empty()).then_some(job.abbreviation.as_str()))
                .unwrap_or(job.name.as_str());
            let searchable_abbr = if canonical_abbr == job.abbreviation {
                ""
            } else {
                canonical_abbr
            };
            index_writer.add_document(doc!(
                title_field => name,
                type_field => "job equipment", // Renamed from "job"
                url_field => format!("/items/jobset/{canonical_abbr}"),
                icon_id_field => 0i64,
                category_field => searchable_abbr,
                display_category_field => "",
                kind_field => kind_terms("job equipment"),
            ))?;
        }
    }

    // Index Currencies — the same set the Currency Exchange page lists:
    // what the special shops *take* for marketable goods. `SpecialShop.item`
    // is the received item, and reading it here once listed "Wolf Barding"
    // as a currency while "Wolf Mark" was unreachable.
    for id in exchange_currencies(data) {
        if en_data
            .items
            .get(&id)
            .is_some_and(|en_item| en_item.name == "Gil" || en_item.name == "MGP")
        {
            continue;
        }
        let Some(item) = data.items.get(&id) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        let category_name = data
            .item_ui_categorys
            .get(&ItemUiCategoryId(item.item_ui_category))
            .map(|c| c.name.as_str())
            .unwrap_or("");
        index_writer.add_document(doc!(
            title_field => item.name.as_str(),
            type_field => "currency",
            url_field => format!("/currency-exchange/{}", id.0),
            icon_id_field => id.0 as i64, // Use Item ID for image lookup
            category_field => "",
            display_category_field => category_name,
            kind_field => kind_terms("currency"),
        ))?;
    }

    // Index Recipes
    //
    // The item index only covers marketable items, so a craft whose result
    // is untradeable — rarefied collectables, quest turn-ins — had no way
    // into the search box even when every ingredient is bought on the
    // market (issue #1384). Recipes are indexed for every craftable item,
    // untradeable or not, since the planner is worth reaching directly;
    // `type_weight` keeps them under the item page.
    //
    // Several recipes can share a result item (cross-class crafts). Index
    // the lowest recipe id of each so the list holds one row per craftable
    // item rather than the same name repeated per job.
    let mut recipe_by_result: BTreeMap<i32, RecipeId> = BTreeMap::new();
    for (id, recipe) in &data.recipes {
        if recipe.item_result == 0 {
            continue;
        }
        let first = recipe_by_result.entry(recipe.item_result).or_insert(*id);
        if id.0 < first.0 {
            *first = *id;
        }
    }

    // Resolve Carpenter's row id from English data (`CRP`), since localized
    // packs translate `ClassJob::abbreviation`.
    let carpenter = carpenter_row(en_data);
    for (item_id, recipe_id) in recipe_by_result {
        let (Some(item), Some(recipe)) = (
            data.items.get(&ItemId(item_id)),
            data.recipes.get(&recipe_id),
        ) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }

        index_writer.add_document(doc!(
            title_field => item.name.as_str(),
            type_field => "recipe",
            url_field => format!("/recipe/{}", recipe_id.0),
            icon_id_field => item_id as i64, // Use Item ID for image lookup
            // Left unsearchable on purpose: the recipe is found by the name
            // of what it makes, the same string the item document holds.
            category_field => "",
            display_category_field => recipe_label(data, carpenter, recipe),
            kind_field => kind_terms("recipe"),
        ))?;
    }

    // Index NPCs — every vendor, exchange or collectables counter with a
    // `/npc/:id` page.
    // Generic names ("Merchant & Mender") repeat across the world, so the
    // zone is both the subtitle and a low-weight searchable term.
    for id in shop_npcs(data) {
        let Some(resident) = data.e_npc_residents.get(&id) else {
            continue;
        };
        if resident.singular.is_empty() {
            continue;
        }
        let zone = npc_zone(data, id);
        index_writer.add_document(doc!(
            title_field => title_case(&resident.singular),
            type_field => "npc",
            url_field => format!("/npc/{}", id.0),
            icon_id_field => 0i64,
            category_field => zone.as_str(),
            display_category_field => zone.as_str(),
            kind_field => kind_terms("npc"),
        ))?;
    }

    // Index Ventures — one doc per reward item (lowest task id, like
    // recipes), landing on the analyzer with that row revealed.
    // `venture_rewards` is sorted by task id, so `or_insert` keeps the
    // lowest.
    let mut venture_by_item: BTreeMap<i32, VentureReward> = BTreeMap::new();
    for reward in venture_rewards(data) {
        venture_by_item.entry(reward.item.0).or_insert(reward);
    }
    for (item_id, reward) in venture_by_item {
        let Some(item) = data.items.get(&ItemId(item_id)) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        index_writer.add_document(doc!(
            title_field => item.name.as_str(),
            type_field => "venture",
            url_field => format!("/venture-analyzer?item={item_id}"),
            icon_id_field => item_id as i64,
            category_field => "",
            display_category_field => venture_label(data, &reward),
            kind_field => kind_terms("venture"),
        ))?;
    }

    // Index Scrip sources — crafted collectable turn-ins (the page can't
    // price gathered ones yet) and the crafter scrips themselves. A
    // turn-in that several counters accept keeps its best payout.
    let mut best_turn_in: BTreeMap<i32, (ScripType, u32)> = BTreeMap::new();
    for turn_in in scrip_turn_ins(data) {
        if turn_in.scrip_type.is_gatherer() || turn_in.scrip_type.filter_key().is_none() {
            continue;
        }
        let entry = best_turn_in
            .entry(turn_in.item_id)
            .or_insert((turn_in.scrip_type, turn_in.scrip_amount));
        if turn_in.scrip_amount > entry.1 {
            *entry = (turn_in.scrip_type, turn_in.scrip_amount);
        }
    }
    for (item_id, (scrip, amount)) in best_turn_in {
        let Some(item) = data.items.get(&ItemId(item_id)) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        let scrip_name = scrip_item(en_data, scrip)
            .and_then(|id| data.items.get(&id))
            .map(|i| i.name.as_str())
            .filter(|name| !name.is_empty())
            .or_else(|| scrip.item_name())
            .unwrap_or("Scrip");
        index_writer.add_document(doc!(
            title_field => item.name.as_str(),
            type_field => "scrip source",
            url_field => format!("/scrip-sources?item={item_id}"),
            icon_id_field => item_id as i64,
            category_field => "",
            display_category_field => format!("{amount} {scrip_name}"),
            kind_field => kind_terms("scrip source"),
        ))?;
    }
    for scrip in [ScripType::OrangeCrafters, ScripType::PurpleCrafters] {
        // Resolve the scrip's item id from English data because `scrip_item`
        // matches English names, then look up the localized item name.
        let (Some(id), Some(key)) = (scrip_item(en_data, scrip), scrip.filter_key()) else {
            continue;
        };
        let Some(item) = data.items.get(&id) else {
            continue;
        };
        if item.name.is_empty() {
            continue;
        }
        index_writer.add_document(doc!(
            title_field => item.name.as_str(),
            type_field => "scrip source",
            url_field => format!("/scrip-sources?scrip={key}"),
            icon_id_field => id.0 as i64,
            category_field => "",
            display_category_field => "Scrip sources",
            kind_field => kind_terms("scrip source"),
        ))?;
    }

    index_writer.commit()?;
    info!(
        locale = lang.to_path_part(),
        "SearchService: Indexing complete."
    );

    let reader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()?;

    // Pre-build reusable parsers once per locale so hot-path searches perform
    // zero QueryParser allocations per keystroke.
    let mut exact_parser =
        QueryParser::for_index(&index, vec![title_field, category_field, kind_field]);
    exact_parser.set_field_boost(title_field, 5.0);
    exact_parser.set_field_boost(category_field, 1.0);
    exact_parser.set_field_boost(kind_field, KIND_BOOST);

    // Fuzzy Levenshtein matching is only enabled for Latin-script locales; on
    // 1-2 char CJK n-grams, edit distance 2 would match every token in the
    // vocabulary. CJK locales instead fall back to a weighted n-gram union.
    let fuzzy_parser = (!is_cjk(lang)).then(|| {
        let mut parser = QueryParser::for_index(&index, vec![title_field, category_field]);
        parser.set_field_boost(title_field, 0.5);
        parser.set_field_boost(category_field, 0.1);
        parser.set_field_fuzzy(title_field, false, 2, true);
        parser.set_field_fuzzy(category_field, false, 1, true);
        parser
    });

    Ok(LocaleIndex {
        reader,
        exact_parser,
        fuzzy_parser,
        cjk_analyzer,
        title_field,
        type_field,
        url_field,
        icon_id_field,
        category_field,
        display_category_field,
    })
}

impl LocaleIndex {
    fn build_cjk_relaxed_query(&self, query_str: &str) -> Option<Box<dyn Query>> {
        let mut analyzer = self.cjk_analyzer.as_ref()?.clone();
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for word in query_str.split_whitespace() {
            let mut stream = analyzer.token_stream(word);
            while stream.advance() {
                let text = stream.token().text.as_str();
                if text.trim().is_empty() || !seen.insert(text.to_owned()) {
                    continue;
                }
                let char_len = text.chars().count();
                let (title_boost, category_boost) = if char_len >= 2 {
                    (0.25_f32, 0.05_f32)
                } else {
                    (0.05_f32, 0.01_f32)
                };
                let title_term = Term::from_field_text(self.title_field, text);
                clauses.push((
                    Occur::Should,
                    Box::new(BoostQuery::new(
                        Box::new(TermQuery::new(title_term, IndexRecordOption::WithFreqs)),
                        title_boost,
                    )),
                ));
                let category_term = Term::from_field_text(self.category_field, text);
                clauses.push((
                    Occur::Should,
                    Box::new(BoostQuery::new(
                        Box::new(TermQuery::new(category_term, IndexRecordOption::WithFreqs)),
                        category_boost,
                    )),
                ));
            }
        }

        if clauses.is_empty() {
            None
        } else {
            Some(Box::new(BooleanQuery::new(clauses)))
        }
    }

    fn search(&self, query_str: &str, limit: usize) -> Vec<SearchResult> {
        if limit == 0 {
            return vec![];
        }
        let query_str = plain_text_query(query_str);
        if query_str.trim().is_empty() {
            return vec![];
        }

        let searcher = self.reader.searcher();
        // More candidates than the box shows: `rank_with_limit` reweights by
        // result type afterwards, so the final list isn't tantivy's raw top N.
        let candidates = SEARCH_CANDIDATES.max(limit.saturating_mul(6));
        let collector = TopDocs::with_limit(candidates).order_by_score();

        let top_docs = if let Some(fuzzy_parser) = &self.fuzzy_parser {
            let exact_query = self.exact_parser.parse_query(&query_str);
            let fuzzy_query = fuzzy_parser.parse_query(&query_str);

            let query = match (exact_query, fuzzy_query) {
                (Ok(eq), Ok(fq)) => Box::new(BooleanQuery::union(vec![eq, fq])) as Box<dyn Query>,
                (Ok(eq), Err(_)) => eq,
                (Err(_), Ok(fq)) => fq,
                (Err(e), Err(_)) => {
                    warn!("SearchService: Invalid query '{}': {}", query_str, e);
                    return vec![];
                }
            };

            match searcher.search(&query, &collector) {
                Ok(docs) => docs,
                Err(e) => {
                    error!("SearchService: Search execution failed: {}", e);
                    return vec![];
                }
            }
        } else {
            let exact_query = self.exact_parser.parse_query(&query_str);
            match exact_query {
                Ok(eq) => {
                    let exact_docs = match searcher.search(&eq, &collector) {
                        Ok(docs) => docs,
                        Err(e) => {
                            error!("SearchService: Search execution failed: {}", e);
                            return vec![];
                        }
                    };
                    if exact_docs.len() >= limit {
                        exact_docs
                    } else if let Some(relaxed) = self.build_cjk_relaxed_query(&query_str) {
                        let combined = BooleanQuery::union(vec![eq, relaxed]);
                        match searcher.search(&combined, &collector) {
                            Ok(docs) => docs,
                            Err(e) => {
                                error!("SearchService: Relaxed CJK search failed: {}", e);
                                exact_docs
                            }
                        }
                    } else {
                        exact_docs
                    }
                }
                Err(e) => {
                    if let Some(relaxed) = self.build_cjk_relaxed_query(&query_str) {
                        match searcher.search(&relaxed, &collector) {
                            Ok(docs) => docs,
                            Err(err) => {
                                error!("SearchService: Relaxed CJK search failed: {}", err);
                                return vec![];
                            }
                        }
                    } else {
                        warn!("SearchService: Invalid query '{}': {}", query_str, e);
                        return vec![];
                    }
                }
            }
        };

        let results = top_docs
            .into_iter()
            .filter_map(|(score, doc_address)| {
                let retrieved_doc: tantivy::schema::TantivyDocument =
                    match searcher.doc(doc_address) {
                        Ok(doc) => doc,
                        Err(e) => {
                            error!("SearchService: Failed to retrieve doc: {}", e);
                            return None;
                        }
                    };
                let title = retrieved_doc
                    .get_first(self.title_field)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let result_type = retrieved_doc
                    .get_first(self.type_field)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let url = retrieved_doc
                    .get_first(self.url_field)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let icon_id = retrieved_doc
                    .get_first(self.icon_id_field)
                    .and_then(|v| v.as_i64())
                    .map(|v| v as i32);
                let category = retrieved_doc
                    .get_first(self.display_category_field)
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());

                Some(SearchResult {
                    score,
                    title,
                    result_type,
                    url,
                    icon_id,
                    category,
                })
            })
            .collect();

        rank_with_limit(results, &query_str, limit)
    }
}

impl SearchService {
    /// Initializes the search service, eagerly building the English index and
    /// leaving the other 6 FFXIV locale indexes lazily initialized on first
    /// search so non-English locales consume zero RAM until requested.
    pub fn new() -> anyhow::Result<Self> {
        let en_index = build_locale_index(Language::En)?;
        let locales = std::array::from_fn(|_| OnceLock::new());
        let _ = locales[language_index(Language::En)].set(Some(en_index));
        Ok(Self {
            inner: Arc::new(SearchServiceInner { locales }),
        })
    }

    fn locale_index(&self, lang: Language) -> Option<&LocaleIndex> {
        self.inner.locales[language_index(lang)]
            .get_or_init(|| match build_locale_index(lang) {
                Ok(index) => Some(index),
                Err(err) => {
                    error!(
                        locale = lang.to_path_part(),
                        "SearchService: failed to build locale index: {err}"
                    );
                    None
                }
            })
            .as_ref()
    }

    /// Searches the specified FFXIV locale index, lazily constructing that
    /// locale's Tantivy index on first use.
    pub fn search_in_locale(
        &self,
        lang: Language,
        query_str: &str,
        limit: usize,
    ) -> Vec<SearchResult> {
        if limit == 0 {
            return vec![];
        }
        let Some(locale) = self.locale_index(lang) else {
            return vec![];
        };
        locale.search(query_str, limit)
    }

    /// Searches the English index using [`DEFAULT_SEARCH_LIMIT`].
    pub fn search(&self, query_str: &str) -> Vec<SearchResult> {
        self.search_in_locale(Language::En, query_str, DEFAULT_SEARCH_LIMIT)
    }

    /// Runs [`Self::search_in_locale`] on Tokio's blocking thread pool so
    /// Tantivy indexing/querying never stalls async worker threads.
    pub async fn search_in_locale_blocking(
        &self,
        lang: Language,
        query_str: String,
        limit: usize,
    ) -> Vec<SearchResult> {
        if limit == 0 {
            return vec![];
        }
        let service = self.clone();
        match tokio::task::spawn_blocking(move || service.search_in_locale(lang, &query_str, limit))
            .await
        {
            Ok(results) => results,
            Err(err) => {
                error!(
                    locale = lang.to_path_part(),
                    "SearchService: blocking search task failed: {err}"
                );
                vec![]
            }
        }
    }

    /// Runs [`Self::search`] on Tokio's blocking thread pool.
    pub async fn search_blocking(&self, query_str: String) -> Vec<SearchResult> {
        self.search_in_locale_blocking(Language::En, query_str, DEFAULT_SEARCH_LIMIT)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_query_strips_query_syntax_the_index_never_saw() {
        // Every char the tokenizer split on becomes a separator, so the query
        // yields exactly the tokens the index holds.
        assert_eq!(
            plain_text_query("courtly lover's scepter"),
            "courtly lover s scepter"
        );
        assert_eq!(
            plain_text_query("Skybuilders' Alembic"),
            "skybuilders  alembic"
        );
        assert_eq!(
            plain_text_query("title:foo (bar) \"baz\" -qux^2 ["),
            "title foo  bar   baz   qux 2  "
        );
        // Uppercase operators are lowercased into ordinary words.
        assert_eq!(
            plain_text_query("Ring AND Thing OR NOT IN"),
            "ring and thing or not in"
        );
    }

    /// Issue #1298: typing the item's real name, apostrophe included, returned
    /// nothing because tantivy's grammar treats `'` as a phrase delimiter and
    /// an unbalanced one is a parse error.
    #[test]
    fn finds_an_item_whose_name_has_an_apostrophe() {
        let service = SearchService::new().expect("index builds from embedded data");
        let data = xiv_gen_db::data();
        let item = data
            .items
            .values()
            .find(|i| i.item_search_category > 0 && i.name.contains("'s "))
            .expect("game data has a marketable possessive item name");

        let query = item.name.to_lowercase();
        let results = service.search(&query);
        assert!(
            results.iter().any(|r| r.title == item.name),
            "searching {query:?} did not return {:?}, got {:?}",
            item.name,
            results.iter().map(|r| &r.title).collect::<Vec<_>>()
        );
    }

    fn result(result_type: &str, score: f32) -> SearchResult {
        SearchResult {
            score,
            title: "Iron Ingot".to_string(),
            result_type: result_type.to_string(),
            url: format!("/{result_type}"),
            icon_id: None,
            category: None,
        }
    }

    #[test]
    fn a_recipe_never_outranks_an_equally_good_item_match() {
        // Both documents hold the same title, so tantivy scores them alike;
        // the type weight is what decides the order.
        let ranked = rank(
            vec![result("recipe", 10.0), result("item", 10.0)],
            "iron ingot",
        );
        assert_eq!(
            ranked.iter().map(|r| &r.result_type).collect::<Vec<_>>(),
            ["item", "recipe"]
        );
    }

    #[test]
    fn a_much_better_recipe_match_still_ranks_first() {
        let ranked = rank(
            vec![result("item", 10.0), result("recipe", 30.0)],
            "iron ingot",
        );
        assert_eq!(
            ranked.first().map(|r| r.result_type.as_str()),
            Some("recipe")
        );
    }

    #[test]
    fn naming_the_type_lifts_it_over_an_equally_good_item_match() {
        for (query, lifted) in [
            ("iron ingot recipe", "recipe"),
            ("iron ingot recipes", "recipe"),
            ("iron ingot crafting", "recipe"),
            ("iron ingot venture", "venture"),
            ("iron ingot scrip", "scrip source"),
            ("iron ingot vendor", "npc"),
        ] {
            let ranked = rank(
                vec![
                    result("item", 10.0),
                    result("recipe", 10.0),
                    result("venture", 10.0),
                    result("scrip source", 10.0),
                    result("npc", 10.0),
                ],
                query,
            );
            assert_eq!(
                ranked.first().map(|r| r.result_type.as_str()),
                Some(lifted),
                "{query:?}"
            );
        }
    }

    #[test]
    fn a_much_better_item_match_still_beats_a_nudged_type() {
        let ranked = rank(
            vec![result("item", 30.0), result("recipe", 10.0)],
            "iron ingot recipe",
        );
        assert_eq!(ranked.first().map(|r| r.result_type.as_str()), Some("item"));
    }

    #[test]
    fn rank_returns_at_most_a_boxful() {
        let ranked = rank((0..50).map(|i| result("item", i as f32)).collect(), "");
        assert_eq!(ranked.len(), SEARCH_RESULTS);
        assert_eq!(ranked.first().map(|r| r.score), Some(49.0));
    }

    /// Names of every craftable item whose result is (or isn't) marketable,
    /// ordered by item id. The game data lives in hash maps, so the order has
    /// to be pinned for a sample to mean the same thing on every run.
    fn craftable_item_names(marketable: bool) -> Vec<&'static str> {
        let data = xiv_gen_db::data();
        let mut names: Vec<(i32, &str)> = data
            .recipes
            .values()
            .filter_map(|recipe| {
                let item = data.items.get(&ItemId(recipe.item_result))?;
                (((item.item_search_category > 0) == marketable) && !item.name.is_empty())
                    .then_some((recipe.item_result, item.name.as_str()))
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        names.into_iter().map(|(_, name)| name).collect()
    }

    /// A spread of `count` names taken across the whole population rather than
    /// its first rows, which are all starter-tier crafts.
    fn spread(names: &[&'static str], count: usize) -> Vec<&'static str> {
        names
            .iter()
            .step_by((names.len() / count).max(1))
            .take(count)
            .copied()
            .collect()
    }

    /// Issue #1384: a craft whose result can't be sold has no item page in the
    /// index, so before recipes were indexed there was no way to search for it
    /// even though its ingredients are bought on the market.
    ///
    /// This is what [`type_weight`] is calibrated against — a heavier demotion
    /// pushes these off the ten-row list, because nothing else in the index
    /// carries their name.
    #[test]
    fn finds_a_craft_whose_result_is_not_marketable() {
        let service = SearchService::new().expect("index builds from embedded data");
        let names = craftable_item_names(false);
        assert!(
            !names.is_empty(),
            "game data should have untradeable craft results"
        );

        // A spread rather than all 1851 of them: each one runs a real query
        // against a real index.
        for name in spread(&names, 40) {
            let results = service.search(name);
            assert!(
                results
                    .iter()
                    .any(|r| r.result_type == "recipe" && r.title == name),
                "searching {name:?} returned no recipe, got {:?}",
                results
                    .iter()
                    .map(|r| (&r.title, &r.result_type))
                    .collect::<Vec<_>>()
            );
        }
    }

    /// The ordering half of [`type_weight`]: when a craftable item is
    /// marketable it has both documents, and the item page always comes first.
    #[test]
    fn a_recipe_never_outranks_its_own_item_page() {
        let service = SearchService::new().expect("index builds from embedded data");
        let names = craftable_item_names(true);
        assert!(!names.is_empty(), "game data should have marketable crafts");

        let mut paired = 0;
        for name in spread(&names, 40) {
            let results = service.search(name);
            let position = |result_type: &str| {
                results
                    .iter()
                    .position(|r| r.title == name && r.result_type == result_type)
            };
            // A recipe can be crowded out of the ten rows by other items whose
            // names share a word — that's the demotion working. Reaching the
            // list without its own item page above it is what must not happen.
            if let Some(recipe_at) = position("recipe") {
                let item_at = position("item").unwrap_or_else(|| {
                    panic!("{name:?} listed its recipe with no item page in the results")
                });
                assert!(
                    item_at < recipe_at,
                    "{name:?} listed its recipe ({recipe_at}) above its item page ({item_at})"
                );
                paired += 1;
            }
        }
        assert!(
            paired > 0,
            "no marketable craft in the sample surfaced its recipe at all -- the recipe weight is burying them"
        );
    }

    #[test]
    fn a_recipe_result_carries_the_crafter_as_its_category() {
        let data = xiv_gen_db::data();
        let carpenter = carpenter_row(data);
        // Placeholder recipes can have no level. Pick a real, leveled craft
        // deterministically instead of relying on HashMap iteration order.
        let recipe = data
            .recipes
            .iter()
            .filter(|(_, recipe)| {
                recipe.craft_type == 0
                    && data
                        .items
                        .get(&ItemId(recipe.item_result))
                        .is_some_and(|item| !item.name.is_empty())
                    && data
                        .recipe_level_tables
                        .get(&RecipeLevelTableId(recipe.recipe_level_table))
                        .is_some_and(|level| level.class_job_level > 0)
            })
            .min_by_key(|(id, _)| id.0)
            .map(|(_, recipe)| recipe)
            .expect("game data has a carpenter recipe with a positive level");
        assert!(
            recipe_label(data, carpenter, recipe).starts_with("CRP Lv. "),
            "unexpected label {:?}",
            recipe_label(data, carpenter, recipe)
        );
    }

    #[test]
    fn query_syntax_characters_never_produce_a_parse_failure() {
        let service = SearchService::new().expect("index builds from embedded data");
        for query in ["lover's", "(", "\"", "title:", "[", "*", "AND", "'"] {
            // Must not panic; results may legitimately be empty.
            let _ = service.search(query);
        }
        assert!(!service.search("lover's").is_empty());
    }

    fn titles_of(results: &[SearchResult], result_type: &str) -> Vec<String> {
        results
            .iter()
            .filter(|r| r.result_type == result_type)
            .map(|r| r.title.clone())
            .collect()
    }

    fn summary(results: &[SearchResult]) -> Vec<(&str, &str)> {
        results
            .iter()
            .map(|r| (r.title.as_str(), r.result_type.as_str()))
            .collect()
    }

    /// Currencies are what a special shop *takes*, not what it hands out.
    /// `SpecialShop.item` is the received item, and indexing it left
    /// "Wolf Mark" unreachable while listing received goods as currencies.
    #[test]
    fn currencies_are_what_the_shops_take() {
        let service = SearchService::new().expect("index builds from embedded data");
        for name in ["Wolf Mark", "Fae Fancy"] {
            let results = service.search(name);
            assert!(
                titles_of(&results, "currency").iter().any(|t| t == name),
                "{name:?} not a currency result: {:?}",
                summary(&results)
            );
        }
        // A received item must never surface as a currency. Only that title
        // is checked: the fuzzy match on "Horn" legitimately pulls in real
        // currencies such as "Ixion Horn", and whether one makes the top
        // results depends on tie order (this failed intermittently on main).
        let results = service.search("Fenrir Horn");
        assert!(
            !titles_of(&results, "currency")
                .iter()
                .any(|t| t == "Fenrir Horn"),
            "{:?}",
            summary(&results)
        );
    }

    /// Every currency the exchange page lists is reachable by its full name.
    #[test]
    fn every_exchange_currency_is_findable() {
        let service = SearchService::new().expect("index builds from embedded data");
        let data = xiv_gen_db::data();
        for id in ultros_game_sources::exchange_currencies(data) {
            let name = &data.items[&id].name;
            let results = service.search(name);
            assert!(
                results
                    .iter()
                    .any(|r| r.result_type == "currency" && &r.title == name),
                "{name:?} missing: {:?}",
                summary(&results)
            );
        }
    }

    #[test]
    fn kind_terms_cover_every_indexed_type() {
        for t in [
            "item",
            "category",
            "job equipment",
            "currency",
            "recipe",
            "venture",
            "npc",
            "scrip source",
        ] {
            assert!(!kind_terms(t).is_empty(), "{t} has no kind terms");
        }
    }

    /// Naming the type in the query lifts that type over the item page.
    #[test]
    fn adding_recipe_to_the_query_lifts_the_recipe_over_the_item() {
        let service = SearchService::new().expect("index builds from embedded data");
        let names = craftable_item_names(true);
        let mut checked = 0;
        for name in spread(&names, 40) {
            let plain = service.search(name);
            let position = |results: &[SearchResult], result_type: &str| {
                results
                    .iter()
                    .position(|r| r.title == name && r.result_type == result_type)
            };
            let (Some(item_at), Some(recipe_at)) =
                (position(&plain, "item"), position(&plain, "recipe"))
            else {
                continue;
            };
            assert!(
                item_at < recipe_at,
                "{name:?}: plain query should list item first"
            );
            let nudged = service.search(&format!("{name} recipe"));
            let recipe_at = position(&nudged, "recipe")
                .unwrap_or_else(|| panic!("{name:?} recipe: recipe fell off the list"));
            assert!(
                position(&nudged, "item").is_none_or(|i| recipe_at < i),
                "{name:?} recipe: recipe ({recipe_at}) still below item: {:?}",
                summary(&nudged)
            );
            checked += 1;
        }
        assert!(checked > 0, "no sample had both documents");
    }

    #[test]
    fn title_case_capitalises_each_word_and_leaves_the_rest() {
        assert_eq!(title_case("merchant & mender"), "Merchant & Mender");
        assert_eq!(title_case("Syneyhil"), "Syneyhil");
        assert_eq!(title_case("o'bhari"), "O'bhari");
        assert_eq!(title_case(""), "");
    }

    /// The exchange and collectables NPCs #1562 gave pages to are indexed
    /// too, not only the gil-shop vendors: a scrip exchange and a collectable
    /// appraiser (neither has a gil shop) each surface as an NPC result.
    #[test]
    fn exchange_and_collectables_npcs_are_indexed() {
        let service = SearchService::new().expect("index builds from embedded data");
        for (query, title) in [
            ("scrip exchange", "Scrip Exchange"),
            ("collectable appraiser", "Collectable Appraiser"),
        ] {
            let results = service.search(query);
            assert!(
                results
                    .iter()
                    .any(|r| r.result_type == "npc" && r.title == title),
                "{query:?} did not surface an NPC titled {title:?}: {:?}",
                summary(&results)
            );
        }
    }

    /// Every NPC with a page (gil shop, exchange, collectables counter) is
    /// findable by name plus zone.
    #[test]
    fn shop_npcs_are_findable_with_their_zone() {
        let service = SearchService::new().expect("index builds from embedded data");
        let data = xiv_gen_db::data();
        let ids = shop_npcs(data);
        assert!(!ids.is_empty());
        let mut checked = 0;
        for id in ids.iter().step_by((ids.len() / 30).max(1)).take(30) {
            let Some(resident) = data.e_npc_residents.get(id) else {
                continue;
            };
            if resident.singular.is_empty() {
                continue;
            }
            let title = title_case(&resident.singular);
            let zone = npc_zone(data, *id);
            let query = if zone.is_empty() {
                title.clone()
            } else {
                format!("{title} {zone}")
            };
            let results = service.search(&query);
            // Ten "Rising Vendor"s can share a zone; any of them is a correct
            // answer, but the first NPC row must carry the zone asked for.
            let first_npc = results
                .iter()
                .find(|r| r.result_type == "npc" && r.title == title)
                .unwrap_or_else(|| {
                    panic!(
                        "{query:?} found no {title:?}: {:?}",
                        results
                            .iter()
                            .map(|r| (&r.title, &r.url))
                            .collect::<Vec<_>>()
                    )
                });
            if !zone.is_empty() {
                assert_eq!(
                    first_npc.category.as_deref().unwrap_or(""),
                    zone,
                    "{query:?}: first {title:?} row is in the wrong zone"
                );
            }
            checked += 1;
        }
        assert!(checked > 0);
    }

    /// Venture rewards, one name per item, ordered by item id.
    fn venture_reward_names() -> Vec<&'static str> {
        let data = xiv_gen_db::data();
        let mut names: Vec<(i32, &str)> = venture_rewards(data)
            .into_iter()
            .map(|r| (r.item.0, data.items[&r.item].name.as_str()))
            .collect();
        names.sort_unstable();
        names.dedup();
        names.into_iter().map(|(_, n)| n).collect()
    }

    #[test]
    fn venture_rewards_are_findable_and_sit_below_the_item() {
        let service = SearchService::new().expect("index builds from embedded data");
        let names = venture_reward_names();
        assert!(!names.is_empty());
        for name in spread(&names, 40) {
            let results = service.search(name);
            let venture_at = results
                .iter()
                .position(|r| r.result_type == "venture" && r.title == name)
                .unwrap_or_else(|| panic!("{name:?}: no venture row in {:?}", summary(&results)));
            if let Some(item_at) = results
                .iter()
                .position(|r| r.result_type == "item" && r.title == name)
            {
                assert!(
                    item_at < venture_at,
                    "{name:?}: venture above its item page"
                );
            }
            let nudged = service.search(&format!("{name} venture"));
            assert_eq!(
                nudged
                    .first()
                    .map(|r| (r.result_type.as_str(), r.title.as_str())),
                Some(("venture", name)),
                "{name:?} venture: {:?}",
                summary(&nudged)
            );
        }
    }

    #[test]
    fn a_venture_result_names_its_job_and_level() {
        let data = xiv_gen_db::data();
        let reward = venture_rewards(data)
            .into_iter()
            .find(|r| data.items[&r.item].name == "Aldgoat Skin")
            .expect("Aldgoat Skin venture");
        let label = venture_label(data, &reward);
        assert!(label.ends_with(&format!("Lv. {}", reward.level)), "{label}");
        assert!(!label.starts_with("Lv."), "{label}: job missing");
    }

    #[test]
    fn crafted_turn_ins_are_scrip_sources_and_gathered_ones_are_not() {
        let service = SearchService::new().expect("index builds from embedded data");
        let data = xiv_gen_db::data();
        let turn_ins = scrip_turn_ins(data);
        let mut crafted: Vec<(i32, &str)> = turn_ins
            .iter()
            .filter(|t| !t.scrip_type.is_gatherer() && t.scrip_type.filter_key().is_some())
            .filter_map(|t| Some((t.item_id, data.items.get(&ItemId(t.item_id))?.name.as_str())))
            .collect();
        crafted.sort_unstable();
        crafted.dedup();
        let names: Vec<&str> = crafted.iter().map(|(_, n)| *n).collect();
        for name in spread(&names, 40) {
            let results = service.search(name);
            assert!(
                results
                    .iter()
                    .any(|r| r.result_type == "scrip source" && r.title == name),
                "{name:?}: {:?}",
                summary(&results)
            );
        }
        let gathered = turn_ins
            .iter()
            .find(|t| t.scrip_type.is_gatherer())
            .and_then(|t| data.items.get(&ItemId(t.item_id)))
            .expect("a gathered turn-in");
        let results = service.search(&gathered.name);
        assert!(
            titles_of(&results, "scrip source")
                .iter()
                .all(|t| t != &gathered.name),
            "{:?}",
            summary(&results)
        );
    }

    /// The scrip currencies themselves land on the sources page. (They are
    /// not exchange currencies: no special shop takes them for a marketable
    /// item, so the exchange page doesn't list them either.)
    #[test]
    fn crafter_scrips_land_on_the_sources_page() {
        let service = SearchService::new().expect("index builds from embedded data");
        let data = xiv_gen_db::data();
        for scrip in [ScripType::OrangeCrafters, ScripType::PurpleCrafters] {
            let id = scrip_item(data, scrip).unwrap();
            let name = &data.items[&id].name;
            let results = service.search(name);
            let urls: Vec<&str> = results
                .iter()
                .filter(|r| &r.title == name)
                .map(|r| r.url.as_str())
                .collect();
            let sources = format!("/scrip-sources?scrip={}", scrip.filter_key().unwrap());
            assert!(urls.contains(&sources.as_str()), "{urls:?}");
        }
        for scrip in [ScripType::OrangeGatherers, ScripType::PurpleGatherers] {
            let id = scrip_item(data, scrip).unwrap();
            let name = &data.items[&id].name;
            let results = service.search(name);
            // The crafter scrips share most of the name and may well appear;
            // the gatherer scrip itself must not offer a sources page.
            assert!(
                results
                    .iter()
                    .all(|r| &r.title != name || !r.url.starts_with("/scrip-sources?scrip=")),
                "{:?}",
                summary(&results)
            );
        }
    }

    const ALL_LANGUAGES: [Language; LOCALE_COUNT] = [
        Language::En,
        Language::Ja,
        Language::De,
        Language::Fr,
        Language::Cn,
        Language::Ko,
        Language::Tc,
    ];

    fn shared_service() -> &'static SearchService {
        static SERVICE: OnceLock<SearchService> = OnceLock::new();
        SERVICE.get_or_init(|| SearchService::new().expect("index builds from embedded data"))
    }

    #[test]
    fn non_english_locale_indexes_are_lazily_initialized() {
        let service = SearchService::new().expect("index builds from embedded data");
        assert!(
            service.inner.locales[language_index(Language::En)]
                .get()
                .is_some()
        );
        for lang in [
            Language::Ja,
            Language::De,
            Language::Fr,
            Language::Cn,
            Language::Ko,
            Language::Tc,
        ] {
            assert!(
                service.inner.locales[language_index(lang)].get().is_none(),
                "{lang:?} should not be initialized until searched"
            );
        }
        // Searching Japanese initializes only Japanese and leaves the others untouched.
        let _ = service.search_in_locale(Language::Ja, "インゴット", 5);
        assert!(
            service.inner.locales[language_index(Language::Ja)]
                .get()
                .is_some()
        );
        assert!(
            service.inner.locales[language_index(Language::Fr)]
                .get()
                .is_none()
        );
    }

    #[test]
    fn finds_iron_ingot_across_all_seven_locales() {
        let service = shared_service();
        let iron_ingot = ItemId(5057);
        for lang in ALL_LANGUAGES {
            let data = xiv_gen_db::data_for(lang);
            let item = data
                .items
                .get(&iron_ingot)
                .unwrap_or_else(|| panic!("ItemId(5057) missing from {lang:?} pack"));
            assert!(
                !item.name.is_empty(),
                "ItemId(5057) has empty name in {lang:?}"
            );

            let results = service.search_in_locale(lang, &item.name, DEFAULT_SEARCH_LIMIT);
            let item_pos = results
                .iter()
                .position(|r| r.result_type == "item" && r.url == "/item/5057")
                .unwrap_or_else(|| {
                    panic!(
                        "{lang:?}: searching {:?} did not return /item/5057, got {:?}",
                        item.name,
                        results
                            .iter()
                            .map(|r| (&r.title, &r.result_type, &r.url))
                            .collect::<Vec<_>>()
                    )
                });
            if let Some(recipe_pos) = results
                .iter()
                .position(|r| r.result_type == "recipe" && r.title == item.name)
            {
                assert!(
                    item_pos < recipe_pos,
                    "{lang:?}: item ({item_pos}) should outrank recipe ({recipe_pos}) for {:?}",
                    item.name
                );
            }
        }
    }

    #[test]
    fn cjk_unspaced_and_substring_queries_match_items() {
        let service = shared_service();
        let iron_ingot = ItemId(5057);

        // Unspaced/partial substring checks across all 4 CJK locales.
        for lang in [Language::Ja, Language::Cn, Language::Tc, Language::Ko] {
            let data = xiv_gen_db::data_for(lang);
            let full_name = &data.items[&iron_ingot].name;
            let chars: Vec<char> = full_name.chars().collect();
            assert!(
                chars.len() >= 2,
                "{lang:?}: expected multi-char name for ItemId(5057), got {full_name:?}"
            );

            // Search by a 2-char (or up to 4-char) inner/prefix substring with no spaces.
            let sub_len = chars.len().min(4);
            let sub: String = chars[..sub_len].iter().collect();
            let sub_results = service.search_in_locale(lang, &sub, DEFAULT_SEARCH_LIMIT);
            assert!(
                !sub_results.is_empty(),
                "{lang:?}: substring query {sub:?} (from {full_name:?}) returned no results"
            );

            // Strip spaces from spaced CJK names (e.g. Korean "철 주괴" -> "철주괴") and
            // verify the relaxed n-gram fallback still locates the exact item.
            if full_name.contains(' ') {
                let compact: String = full_name.chars().filter(|c| !c.is_whitespace()).collect();
                let compact_results =
                    service.search_in_locale(lang, &compact, DEFAULT_SEARCH_LIMIT);
                assert!(
                    compact_results
                        .iter()
                        .any(|r| r.result_type == "item" && r.url == "/item/5057"),
                    "{lang:?}: compact query {compact:?} did not return /item/5057, got {:?}",
                    compact_results
                        .iter()
                        .map(|r| (&r.title, &r.url))
                        .collect::<Vec<_>>()
                );
            }
        }

        // Japanese unspaced item containing Katakana middle dot searched without the dot.
        let ja_data = xiv_gen_db::data_for(Language::Ja);
        let dotted_item = ja_data
            .items
            .iter()
            .filter(|(_, i)| i.item_search_category > 0 && i.name.contains('・'))
            .min_by_key(|(id, _)| id.0)
            .expect("Japanese pack has a marketable item containing middle dot");
        let without_dot = dotted_item.1.name.replace('・', "");
        let expected_url = format!("/item/{}", dotted_item.0.0);
        let results = service.search_in_locale(Language::Ja, &without_dot, DEFAULT_SEARCH_LIMIT);
        assert!(
            results
                .iter()
                .any(|r| r.result_type == "item" && r.url == expected_url),
            "Japanese dotless query {without_dot:?} did not return {expected_url} ({:?}), got {:?}",
            dotted_item.1.name,
            results
                .iter()
                .map(|r| (&r.title, &r.url))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn french_and_german_ascii_folding_and_stemming_match_accented_items() {
        let service = shared_service();

        // French: unaccented "epee" must match items titled with accented "Épée".
        let fr_results = service.search_in_locale(Language::Fr, "epee", DEFAULT_SEARCH_LIMIT);
        assert!(
            fr_results
                .iter()
                .any(|r| r.title.to_lowercase().contains("épée")),
            "French query 'epee' did not match any accented 'Épée' item, got {:?}",
            summary(&fr_results)
        );

        // German: "eisen" matches Eisen items and "eisenbarren" matches ItemId(5057).
        let de_eisen = service.search_in_locale(Language::De, "eisen", DEFAULT_SEARCH_LIMIT);
        assert!(
            de_eisen
                .iter()
                .any(|r| r.title.to_lowercase().contains("eisen")),
            "German query 'eisen' did not match any Eisen item, got {:?}",
            summary(&de_eisen)
        );
        let de_ingot = service.search_in_locale(Language::De, "eisenbarren", DEFAULT_SEARCH_LIMIT);
        assert!(
            de_ingot
                .iter()
                .any(|r| r.result_type == "item" && r.url == "/item/5057"),
            "German query 'eisenbarren' did not return /item/5057, got {:?}",
            de_ingot
                .iter()
                .map(|r| (&r.title, &r.url))
                .collect::<Vec<_>>()
        );

        // German ASCII folding: an umlauted item searched with plain ASCII vowels matches.
        let de_data = xiv_gen_db::data_for(Language::De);
        let umlaut_item = de_data
            .items
            .iter()
            .filter(|(_, i)| {
                i.item_search_category > 0
                    && (i.name.contains('ä')
                        || i.name.contains('ö')
                        || i.name.contains('ü')
                        || i.name.contains('Ä')
                        || i.name.contains('Ö')
                        || i.name.contains('Ü'))
            })
            .min_by_key(|(id, _)| id.0)
            .expect("German pack has marketable items with umlauts");
        let ascii_query = umlaut_item
            .1
            .name
            .replace(['ä', 'Ä'], "a")
            .replace(['ö', 'Ö'], "o")
            .replace(['ü', 'Ü'], "u")
            .replace('ß', "ss");
        let expected_url = format!("/item/{}", umlaut_item.0.0);
        let folded_results =
            service.search_in_locale(Language::De, &ascii_query, DEFAULT_SEARCH_LIMIT);
        assert!(
            folded_results
                .iter()
                .any(|r| r.result_type == "item" && r.url == expected_url),
            "German ASCII-folded query {ascii_query:?} did not return {expected_url} ({:?}), got {:?}",
            umlaut_item.1.name,
            folded_results
                .iter()
                .map(|r| (&r.title, &r.url))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn job_results_emit_canonical_english_acronym_urls_across_locales() {
        let service = shared_service();
        let en_data = xiv_gen_db::data_for(Language::En);
        // Check combat jobs and a crafter whose localized names and abbreviations
        // differ across locales (e.g. DE: MÖN/KRG/ZMR, FR: MOI/GUE/MEN, JA: モ/戦/木).
        let target_abbrs = ["MNK", "WAR", "SAM", "CRP"];

        for lang in ALL_LANGUAGES {
            let data = xiv_gen_db::data_for(lang);
            for &expected_abbr in &target_abbrs {
                let (job_id, _) = en_data
                    .class_jobs
                    .iter()
                    .find(|(_, j)| j.abbreviation == expected_abbr)
                    .unwrap_or_else(|| panic!("English ClassJob {expected_abbr} missing"));
                let localized_job = data
                    .class_jobs
                    .get(job_id)
                    .unwrap_or_else(|| panic!("{lang:?}: ClassJob {job_id:?} missing"));
                assert!(
                    localized_job.job_index > 0 || localized_job.doh_dol_job_index >= 0,
                    "{lang:?}: ClassJob {expected_abbr} is not an indexed job"
                );

                let expected_url = format!("/items/jobset/{expected_abbr}");
                let results =
                    service.search_in_locale(lang, &localized_job.name, DEFAULT_SEARCH_LIMIT);
                assert!(
                    results
                        .iter()
                        .any(|r| r.result_type == "job equipment" && r.url == expected_url),
                    "{lang:?}: searching job {:?} did not yield canonical URL {expected_url}, got {:?}",
                    localized_job.name,
                    results
                        .iter()
                        .map(|r| (&r.title, &r.result_type, &r.url))
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn query_names_type_is_ascii_case_and_plural_insensitive() {
        assert!(query_names_type("iron ingot recipe", "recipe"));
        assert!(query_names_type("IRON INGOT RECIPES", "recipe"));
        assert!(query_names_type("Aldgoat Skin Ventures", "venture"));
        assert!(query_names_type("Merchant VENDOR", "npc"));
        assert!(!query_names_type("iron ingot", "recipe"));
        assert!(!query_names_type("s", "unknown_type"));
        assert!(!query_names_type("", "recipe"));
    }

    #[test]
    fn language_from_code_parses_all_supported_locales() {
        for (code, expected) in [
            ("en", Language::En),
            ("EN", Language::En),
            ("ja", Language::Ja),
            ("Ja", Language::Ja),
            ("de", Language::De),
            ("fr", Language::Fr),
            ("cn", Language::Cn),
            ("ko", Language::Ko),
            ("tc", Language::Tc),
        ] {
            assert_eq!(language_from_code(code), Some(expected), "{code:?}");
        }
        assert_eq!(language_from_code(""), None);
        assert_eq!(language_from_code("es"), None);
        assert_eq!(language_from_code("klingon"), None);
    }

    #[tokio::test]
    async fn blocking_helpers_respect_locale_and_limit() {
        let service = shared_service();

        let empty = service
            .search_in_locale_blocking(Language::En, "iron ingot".to_owned(), 0)
            .await;
        assert!(empty.is_empty());

        let en_limited = service
            .search_in_locale_blocking(Language::En, "ingot".to_owned(), 3)
            .await;
        assert_eq!(en_limited.len(), 3);

        let en_default = service.search_blocking("Iron Ingot".to_owned()).await;
        assert!(
            en_default
                .iter()
                .any(|r| r.result_type == "item" && r.url == "/item/5057")
        );

        let ja_name = xiv_gen_db::data_for(Language::Ja).items[&ItemId(5057)]
            .name
            .clone();
        let ja_results = service
            .search_in_locale_blocking(Language::Ja, ja_name, DEFAULT_SEARCH_LIMIT)
            .await;
        assert!(
            ja_results
                .iter()
                .any(|r| r.result_type == "item" && r.url == "/item/5057")
        );
    }
}
