//! Render an index and one operation or model. The public spec is immutable
//! for the lifetime of this binary. Never fetch an endpoint while rendering.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use serde_json::Value;
use std::{collections::BTreeSet, sync::OnceLock};
use ultros_app::{
    api_reference::*,
    i18n::{Locale, td_string},
};

fn reference() -> Option<&'static OpenApiDoc> {
    static DOC: OnceLock<Option<OpenApiDoc>> = OnceLock::new();
    DOC.get_or_init(|| OpenApiDoc::from_value(crate::web::agent::openapi::openapi_spec()).ok())
        .as_ref()
}

fn model_link(name: &str) -> String {
    let mut params = form_urlencoded::Serializer::new(String::new());
    params.append_pair("model", name);
    format!("?{}#tc-reference-detail", params.finish())
}

fn referenced_models<'a>(schema: &'a Value, names: &mut BTreeSet<&'a str>) {
    if let Some(name) = extract_ref_name(schema) {
        names.insert(name);
    }
    match schema {
        Value::Object(obj) => obj.values().for_each(|v| referenced_models(v, names)),
        Value::Array(array) => array.iter().for_each(|v| referenced_models(v, names)),
        _ => {}
    }
}

#[component]
async fn schema_view(
    cx: &Cx,
    doc: &OpenApiDoc,
    query: &Query,
    schema: &Value,
    current: &str,
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let (resolved, _) = resolve_schema(schema, &doc.schemas, &mut BTreeSet::new());
    let props = extract_properties(resolved);
    let variants = extract_enum_values(resolved);
    let mut links = BTreeSet::new();
    referenced_models(schema, &mut links);
    referenced_models(resolved, &mut links);
    links.retain(|name| *name != current && doc.schemas.contains_key(*name));
    let raw = serde_json::to_string_pretty(resolved).unwrap_or_default();
    let values_prefix = if is_en {
        "Values · ".to_owned()
    } else {
        format!("{} ", td_string!(locale, api_docs_values))
    };
    let required_label = if is_en {
        "required"
    } else {
        td_string!(locale, api_docs_required_field)
    };
    let related_aria = if is_en {
        "Related models"
    } else {
        td_string!(locale, api_docs_data_models)
    };
    let schema_json_label = if is_en {
        "Schema JSON"
    } else {
        td_string!(locale, api_docs_raw_schema_json)
    };
    Ok(view! {
        <div class="tc-schema">
            <code>(summarize_schema_type(schema))</code>
            if let Some(text)=resolved.get("description").and_then(Value::as_str){<p>(text)</p>}
            if !variants.is_empty(){<p>(values_prefix)<code>(variants.join(" · "))</code></p>}
            if !props.is_empty(){
                <dl class="tc-properties">
                    for prop in props{
                        <dt><code>(prop.name)</code> if prop.required{<small>(required_label)</small>}</dt>
                        <dd><code>(prop.type_label)</code> if !prop.description.is_empty(){<p>(prop.description)</p>}</dd>
                    }
                </dl>
            }
            if !links.is_empty(){
                <nav aria-label=(related_aria) class="tc-access-tags">
                    for name in links{<a href=(query.nav(model_link(name)))>(name)</a>}
                </nav>
            }
            <details><summary>(schema_json_label)</summary><pre><code>(raw)</code></pre></details>
        </div>
    })
}

fn verb(endpoint: &EndpointDoc) -> &str {
    if endpoint.is_websocket {
        "WS"
    } else {
        &endpoint.method
    }
}

fn runner_enabled(op: &EndpointDoc) -> bool {
    // The explorer documents public reads. A new write operation must never
    // become runnable just because it appeared in the OpenAPI document.
    !op.is_websocket
        && op.path.starts_with("/api/v1/")
        && (op.method == "GET"
            || op.method == "POST"
                && matches!(
                    op.path.as_str(),
                    "/api/v1/floor_history/{world}"
                        | "/api/v1/sparklines/{world}"
                        | "/api/v1/resale_quality/{world}"
                ))
}

fn snippet(doc: &OpenApiDoc, op: &EndpointDoc, values: &BTreeMap<String, String>) -> String {
    if op.is_websocket {
        return build_websocket_example(&doc.base_url, &op.path);
    }
    let path = match build_request_path(&op.path, &op.params, values) {
        Ok(path) => path,
        Err(err) => return err,
    };
    build_curl_command(
        &doc.base_url,
        &op.method,
        &path,
        op.request_body.as_ref().map(|b| b.example_json.as_str()),
    )
}

#[component]
async fn operation(
    cx: &Cx,
    doc: &OpenApiDoc,
    query: &Query,
    op: &EndpointDoc,
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let values = op
        .params
        .iter()
        .map(|p| (p.name.clone(), default_param_value(&op.path, p)))
        .collect::<BTreeMap<_, _>>();
    let enabled = runner_enabled(op);
    let example = snippet(doc, op, &values);
    let label = verb(op);
    let params_legend = td_string!(locale, api_docs_parameters);
    let required_suffix = if is_en {
        " · required".to_owned()
    } else {
        format!(" · {}", td_string!(locale, api_docs_required_field))
    };
    let default_option = if is_en {
        "Default"
    } else {
        td_string!(locale, api_docs_param_default_option)
    };
    let request_body_label = if is_en {
        "Request body"
    } else {
        td_string!(locale, api_docs_request_body)
    };
    let request_schema_label = if is_en {
        "Request schema"
    } else {
        td_string!(locale, api_docs_raw_schema_json)
    };
    let example_heading = if op.is_websocket {
        if is_en {
            "WebSocket example"
        } else {
            td_string!(locale, api_docs_websocket_example)
        }
    } else {
        "cURL"
    };
    let copy_example_label = if is_en {
        "Copy example"
    } else if op.is_websocket {
        td_string!(locale, api_docs_copy)
    } else {
        td_string!(locale, api_docs_copy_curl)
    };
    let send_request_label = if is_en {
        "Send request"
    } else {
        td_string!(locale, api_docs_send_request)
    };
    let copy_response_label = if is_en {
        "Copy response"
    } else {
        td_string!(locale, api_docs_copy_response)
    };
    let show_more_label = td_string!(locale, api_docs_show_more);
    let responses_label = td_string!(locale, api_docs_responses);
    let response_preview_aria = if is_en {
        "Response preview"
    } else {
        responses_label
    };
    Ok(view! {
        <article id="tc-operation" data-operation=(&op.id)>
            <small>(&op.tag)</small>
            <h2><span class="tc-verb" data-method=(label)>(label)</span><code>(&op.path)</code></h2>
            <p><strong>(&op.summary)</strong></p>
            if !op.description.is_empty() && op.description!=op.summary{<p>(&op.description)</p>}
            <form id="tc-runner" data-template=(&op.path) data-method=(label) data-base=(&doc.base_url) autocomplete="off"
                data-copy-failed=(td_string!(locale, api_docs_copy_failed)) data-sending=(td_string!(locale, api_docs_sending))
                data-show-less=(td_string!(locale, related_show_less))
                data-truncated=(td_string!(locale, api_docs_truncated_notice, shown = "{shown}", total = "{total}"))>
                if !op.params.is_empty(){
                    <fieldset>
                        <legend>(params_legend)</legend>
                        for param in &op.params{
                            <label>
                                <span><code>(&param.name)</code>
                                    <small>(&param.location)" · "(&param.type_label) if param.required{(&required_suffix)}</small>
                                    if !param.description.is_empty(){<span>(&param.description)</span>}
                                </span>
                                if param.enum_values.is_empty(){
                                    <input type="text" maxlength="4096" data-param=(&param.name) data-in=(&param.location)
                                        required=(param.required) value=(&values[&param.name])
                                        placeholder=(param.default_value.as_deref().unwrap_or_default())>
                                }else{
                                    <select data-param=(&param.name) data-in=(&param.location) required=(param.required)>
                                        if !param.required{<option value="">(default_option)</option>}
                                        for val in &param.enum_values{<option value=(val) selected=(val==&values[&param.name])>(val)</option>}
                                    </select>
                                }
                            </label>
                        }
                    </fieldset>
                }
                if let Some(body)=op.request_body.as_ref(){
                    <label class="tc-body-editor">
                        <strong>(request_body_label)</strong>
                        <small>(&body.content_type) if body.required{(&required_suffix)}</small>
                        if !body.description.is_empty(){<span>(&body.description)</span>}
                        <textarea rows="5" required=(body.required) spellcheck="false" maxlength="65536">(&body.example_json)</textarea>
                    </label>
                    if let Some(schema)=body.schema.as_ref(){
                        <details><summary>(request_schema_label)</summary>schema_view(doc:doc,query:query,schema:schema,current:"",locale:locale)</details>
                    }
                }
                if enabled || op.is_websocket{
                    <div class="tc-title">
                        <h3>(example_heading)</h3>
                        <div class="tc-controls">
                            <button type="button" data-copy-code="tc-command" hidden="hidden">(copy_example_label)</button>
                            if enabled{<button type="submit" hidden="hidden">(send_request_label)</button>}
                        </div>
                    </div>
                    <pre id="tc-command"><code>(example)</code></pre>
                    if enabled{
                        <noscript><p>(if is_en { "Enable JavaScript to try the request here, or run the example in a terminal." } else { td_string!(locale, api_docs_try_it_out) })</p></noscript>
                        <p id="tc-result-status" role="status"></p>
                        <div id="tc-result" hidden="hidden">
                            <div class="tc-controls">
                                <button type="button" data-copy-code="tc-payload" hidden="hidden">(copy_response_label)</button>
                                <button type="button" data-expand="true" hidden="hidden">(show_more_label)</button>
                            </div>
                            <pre id="tc-payload" tabindex="0" role="region" aria-label=(response_preview_aria)><code></code></pre>
                        </div>
                    }
                }
                <span class="tc-sr" role="status" id="tc-copy-status"></span>
            </form>
            <h3>(responses_label)</h3>
            for response in &op.responses{
                <details class="tc-response">
                    <summary><strong>(&response.status)</strong>" · "(&response.description)</summary>
                    if let Some(mime)=&response.content_type{<small>(mime)</small>}
                    if let Some(s)=response.schema.as_ref(){schema_view(doc:doc,query:query,schema:s,current:"",locale:locale)}
                </details>
            }
        </article>
    })
}

pub(super) async fn render(site: &Site<'_>) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let doc = reference()?;
    let query = &site.query;
    if !query.supports(&["q", "tag", "op", "model", "section"]) {
        return None;
    }
    let models = query.get("section") == "models" || !query.get("model").is_empty();
    let filter = query.get("q").trim();
    let tag = query.get("tag");
    let selected_tag = (!tag.is_empty()).then_some(tag);
    let keyword = filter.to_ascii_lowercase();
    let schemas = doc
        .schemas
        .iter()
        .filter(|(name, _)| models && name.to_ascii_lowercase().contains(&keyword))
        .collect::<Vec<_>>();
    let endpoints = doc
        .endpoints
        .iter()
        .filter(|op| !models && endpoint_matches_filter(op, filter, selected_tag))
        .collect::<Vec<_>>();
    let chosen = if !query.get("op").is_empty() {
        endpoints
            .iter()
            .copied()
            .find(|op| op.id == query.get("op"))
    } else {
        endpoints
            .iter()
            .copied()
            .find(|op| op.id == "getItemListings")
            .or_else(|| endpoints.first().copied())
    };
    let model = if !query.get("model").is_empty() {
        schemas
            .iter()
            .copied()
            .find(|(name, _)| *name == query.get("model"))
    } else {
        schemas.first().copied()
    };
    let count = if models {
        schemas.len()
    } else {
        endpoints.len()
    };
    let index = query.url(&[
        ("op", ""),
        ("model", ""),
        ("section", if models { "models" } else { "" }),
    ]);
    let eyebrow = if is_en {
        format!("API documentation · {}", doc.version)
    } else {
        format!("{} · {}", td_string!(locale, api_docs), doc.version)
    };
    let openapi_json_label = if is_en {
        "OpenAPI JSON"
    } else {
        td_string!(locale, api_docs_download_json)
    };
    let usage_summary = if is_en {
        "Usage and data formats"
    } else {
        td_string!(locale, api_docs_bulk_caching)
    };
    let nav_aria = if is_en {
        "API reference"
    } else {
        td_string!(locale, api_docs)
    };
    let endpoints_tab = if is_en {
        format!("Endpoints · {}", doc.endpoints.len())
    } else {
        td_string!(locale, api_docs_all_count, count = doc.endpoints.len())
    };
    let models_tab = if is_en {
        format!("Models · {}", doc.schemas.len())
    } else {
        td_string!(
            locale,
            api_docs_data_models_count,
            count = doc.schemas.len()
        )
    };
    let search_label = if models {
        if is_en {
            "Find a model"
        } else {
            td_string!(locale, api_docs_filter_schemas_label)
        }
    } else if is_en {
        "Find an endpoint"
    } else {
        td_string!(locale, api_docs_filter_endpoints_label)
    };
    let search_placeholder = if models {
        if is_en {
            "Type name"
        } else {
            td_string!(locale, api_docs_filter_schemas_placeholder)
        }
    } else if is_en {
        "Path, parameter, keyword…"
    } else {
        td_string!(locale, api_docs_filter_endpoints_placeholder)
    };
    let category_label = td_string!(locale, filter_category_label);
    let all_categories_label = if is_en {
        "All categories"
    } else {
        td_string!(locale, all_categories)
    };
    let search_btn = td_string!(locale, search);
    let clear_label = if is_en {
        "Clear"
    } else {
        td_string!(locale, api_docs_reset_filters)
    };
    let empty_text = if is_en {
        "No matches. Try a different search."
    } else if models {
        td_string!(locale, api_docs_no_schemas_match)
    } else {
        td_string!(locale, api_docs_no_endpoints_match)
    };
    let index_aria = if models {
        if is_en {
            "Data models"
        } else {
            td_string!(locale, api_docs_data_models)
        }
    } else if is_en {
        "API endpoints"
    } else {
        td_string!(locale, api_docs)
    };
    let back_index_label = if is_en {
        format!(
            "↑ Browse {count}{}",
            if models { " models" } else { " endpoints" }
        )
    } else if models {
        format!(
            "↑ {}",
            td_string!(locale, api_docs_data_models_count, count = count)
        )
    } else {
        format!(
            "↑ {}",
            td_string!(
                locale,
                api_docs_visible_endpoints,
                visible = count,
                total = doc.endpoints.len()
            )
        )
    };
    let missing_selection = if is_en {
        "No matching reference. Select another entry."
    } else if models {
        td_string!(locale, api_docs_no_schemas_match)
    } else {
        td_string!(locale, api_docs_no_endpoints_match)
    };
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-reference" class="tc-access">
            <div class="tc-title">
                <div><small>(eyebrow)</small><h1>(&doc.title)</h1></div>
                <a class="tc-button" href="/openapi.json">(openapi_json_label)</a>
            </div>
            <details><summary>(usage_summary)</summary><p>(&doc.description)</p></details>
            <nav class="tc-tabs" aria-label=(nav_aria)>
                <a href=(query.nav("/api-docs")) aria-current=((!models).to_string())>(endpoints_tab)</a>
                <a href=(query.nav("?section=models")) aria-current=(models.to_string())>(models_tab)</a>
            </nav>
            <form method="get" action="/api-docs" class="tc-controls tc-lookup">
                (query.lang_field())
                if models{<input type="hidden" name="section" value="models">}
                <label>(search_label)
                    <input type="search" name="q" value=(filter) placeholder=(search_placeholder)>
                </label>
                if !models{
                    <label>(category_label)<select name="tag">
                        <option value="">(all_categories_label)</option>
                        for category in &doc.tags{
                            <option selected=(category.name==tag) value=(&category.name)>(&category.name)</option>
                        }
                    </select></label>
                }
                <button type="submit">(search_btn)</button>
                if selected_tag.is_some()||!filter.is_empty(){<a href=(query.nav(if models{"?section=models"}else{"/api-docs"}))>(clear_label)</a>}
            </form>
            if count==0{
                <p role="status" class="tc-note">(empty_text)</p>
            }else{
                <div class="tc-api-layout">
                    <nav id="tc-api-index" aria-label=(index_aria)>
                        if models{
                            for (name,_) in &schemas{
                                <a href=(format!("{}#tc-reference-detail",query.url(&[("model",name)])))
                                    aria-current=(model.is_some_and(|(key,_)|key==*name).to_string())><code>(name)</code></a>
                            }
                        }else{
                            for group in doc.tags.iter().filter(|g|endpoints.iter().any(|op|op.tag==g.name)){
                                <h2 title=(&group.description)>(&group.name)</h2>
                                for op in endpoints.iter().copied().filter(|op|op.tag==group.name){
                                    <a href=(format!("{}#tc-reference-detail",query.url(&[("op",&op.id)])))
                                        aria-current=(chosen.is_some_and(|x|x.id==op.id).to_string()) title=(&op.summary)>
                                        <span class="tc-verb" data-method=(verb(op))>(verb(op))</span>
                                        <code>(op.path.strip_prefix("/api/v1/").unwrap_or(&op.path))</code>
                                    </a>
                                }
                            }
                        }
                    </nav>
                    <div id="tc-reference-detail" tabindex="-1">
                        <a href=(format!("{index}#tc-api-index")) class="tc-back-index">(back_index_label)</a>
                        if let Some(op)=chosen{operation(doc:doc,query:query,op:op,locale:locale)}
                        else if let Some((name,model))=model{
                            <h2>(name)</h2>
                            schema_view(doc:doc,query:query,schema:model,current:name,locale:locale)
                        }else{<p role="status">(missing_selection)</p>}
                    </div>
                </div>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let page_title = if is_en {
        "API Documentation"
    } else {
        td_string!(locale, api_docs)
    };
    let page_desc = if is_en {
        "Browse Ultros market endpoints, inspect response models and try public requests."
    } else {
        td_string!(locale, api_docs_meta_desc)
    };
    Some(site.page(page_title.into(), page_desc.into(), content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_documented_read_has_a_concrete_example() {
        let doc = reference().unwrap();
        assert!(doc.endpoints.len() > 20);
        let mut ids = BTreeSet::new();
        for op in &doc.endpoints {
            assert!(ids.insert(&op.id));
            let values = op
                .params
                .iter()
                .map(|p| (p.name.clone(), default_param_value(&op.path, p)))
                .collect();
            if let Some(body) = op.request_body.as_ref() {
                use ultros_api_types::{
                    floor_history::FloorHistoryRequest, resale_quality::ResaleQualityRequest,
                    sparklines::SparklinesRequest,
                };
                let example = &body.example_json;
                match op.id.as_str() {
                    "postResaleQuality" => assert!(
                        !serde_json::from_str::<ResaleQualityRequest>(example)
                            .unwrap()
                            .items
                            .is_empty()
                    ),
                    "postSparklines" => assert!(
                        !serde_json::from_str::<SparklinesRequest>(example)
                            .unwrap()
                            .items
                            .is_empty()
                    ),
                    "postFloorHistoryBatch" => assert!(
                        serde_json::from_str::<FloorHistoryRequest>(example)
                            .unwrap()
                            .valid()
                    ),
                    _ => {}
                }
            }
            let example = snippet(doc, op, &values);
            if op.is_websocket {
                assert!(example.contains("msg_type: \"Listings\""));
                assert!(example.contains("filter: { Item: 46010 }"));
                assert!(!runner_enabled(op));
            } else {
                assert!(example.starts_with("curl -s"), "{}: {example}", op.id);
                assert!(!example.contains("{world}"));
            }
        }
        let mut hypothetical = doc.endpoints.first().unwrap().clone();
        hypothetical.method = "POST".to_string();
        hypothetical.path = "/api/v1/list/create".to_string();
        assert!(!runner_enabled(&hypothetical));
    }
}
