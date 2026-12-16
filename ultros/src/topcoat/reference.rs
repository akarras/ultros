//! Render an index and one operation or model. The public spec is immutable
//! for the lifetime of this binary. Never fetch an endpoint while rendering.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use serde_json::Value;
use std::{collections::BTreeSet, sync::OnceLock};
use ultros_app::api_reference::*;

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
    schema: &Value,
    current: &str,
) -> ::topcoat::Result<impl View> {
    let (resolved, _) = resolve_schema(schema, &doc.schemas, &mut BTreeSet::new());
    let props = extract_properties(resolved);
    let variants = extract_enum_values(resolved);
    let mut links = BTreeSet::new();
    referenced_models(schema, &mut links);
    referenced_models(resolved, &mut links);
    links.retain(|name| *name != current && doc.schemas.contains_key(*name));
    let raw = serde_json::to_string_pretty(resolved).unwrap_or_default();
    Ok(view! {
        <div class="tc-schema">
            <code>(summarize_schema_type(schema))</code>
            if let Some(text)=resolved.get("description").and_then(Value::as_str){<p>(text)</p>}
            if !variants.is_empty(){<p>"Values · "<code>(variants.join(" · "))</code></p>}
            if !props.is_empty(){
                <dl class="tc-properties">
                    for prop in props{
                        <dt><code>(prop.name)</code> if prop.required{<small>"Required"</small>}</dt>
                        <dd><code>(prop.type_label)</code> if !prop.description.is_empty(){<p>(prop.description)</p>}</dd>
                    }
                </dl>
            }
            if !links.is_empty(){
                <nav aria-label="Related models" class="tc-access-tags">
                    for name in links{<a href=(model_link(name))>(name)</a>}
                </nav>
            }
            <details><summary>"Schema JSON"</summary><pre><code>(raw)</code></pre></details>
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
async fn operation(cx: &Cx, doc: &OpenApiDoc, op: &EndpointDoc) -> ::topcoat::Result<impl View> {
    let values = op
        .params
        .iter()
        .map(|p| (p.name.clone(), default_param_value(&op.path, p)))
        .collect::<BTreeMap<_, _>>();
    let enabled = runner_enabled(op);
    let example = snippet(doc, op, &values);
    let label = verb(op);
    Ok(view! {
        <article id="tc-operation" data-operation=(&op.id)>
            <small>(&op.tag)</small>
            <h2><span class="tc-verb" data-method=(label)>(label)</span><code>(&op.path)</code></h2>
            <p><strong>(&op.summary)</strong></p>
            if !op.description.is_empty() && op.description!=op.summary{<p>(&op.description)</p>}
            <form id="tc-runner" data-template=(&op.path) data-method=(label) data-base=(&doc.base_url) autocomplete="off">
                if !op.params.is_empty(){
                    <fieldset>
                        <legend>"Parameters"</legend>
                        for param in &op.params{
                            <label>
                                <span><code>(&param.name)</code>
                                    <small>(&param.location)" · "(&param.type_label) if param.required{" · Required"}</small>
                                    if !param.description.is_empty(){<span>(&param.description)</span>}
                                </span>
                                if param.enum_values.is_empty(){
                                    <input type="text" maxlength="4096" data-param=(&param.name) data-in=(&param.location)
                                        required=(param.required) value=(&values[&param.name])
                                        placeholder=(param.default_value.as_deref().unwrap_or_default())>
                                }else{
                                    <select data-param=(&param.name) data-in=(&param.location) required=(param.required)>
                                        if !param.required{<option value="">"Default"</option>}
                                        for val in &param.enum_values{<option value=(val) selected=(val==&values[&param.name])>(val)</option>}
                                    </select>
                                }
                            </label>
                        }
                    </fieldset>
                }
                if let Some(body)=op.request_body.as_ref(){
                    <label class="tc-body-editor">
                        <strong>"Request body"</strong>
                        <small>(&body.content_type) if body.required{" · Required"}</small>
                        if !body.description.is_empty(){<span>(&body.description)</span>}
                        <textarea rows="5" required=(body.required) spellcheck="false" maxlength="65536">(&body.example_json)</textarea>
                    </label>
                    if let Some(schema)=body.schema.as_ref(){
                        <details><summary>"Request schema"</summary>schema_view(doc:doc,schema:schema,current:"")</details>
                    }
                }
                if enabled || op.is_websocket{
                    <div class="tc-title">
                        <h3>(if op.is_websocket{"WebSocket example"}else{"cURL"})</h3>
                        <div class="tc-controls">
                            <button type="button" data-copy-code="tc-command" hidden="hidden">"Copy example"</button>
                            if enabled{<button type="submit" hidden="hidden">"Send request"</button>}
                        </div>
                    </div>
                    <pre id="tc-command"><code>(example)</code></pre>
                    if enabled{
                        <noscript><p>"Enable JavaScript to try the request here, or run the example in a terminal."</p></noscript>
                        <p id="tc-result-status" role="status"></p>
                        <div id="tc-result" hidden="hidden">
                            <div class="tc-controls">
                                <button type="button" data-copy-code="tc-payload">"Copy preview"</button>
                                <button type="button" data-expand="true" hidden="hidden">"Show more"</button>
                            </div>
                            <pre id="tc-payload" tabindex="0" role="region" aria-label="Response preview"><code></code></pre>
                        </div>
                    }
                }
                <span class="tc-sr" role="status" id="tc-copy-status"></span>
            </form>
            <h3>"Responses"</h3>
            for response in &op.responses{
                <details class="tc-response">
                    <summary><strong>(&response.status)</strong>" · "(&response.description)</summary>
                    if let Some(mime)=&response.content_type{<small>(mime)</small>}
                    if let Some(s)=response.schema.as_ref(){schema_view(doc:doc,schema:s,current:"")}
                </details>
            }
        </article>
    })
}

pub(super) async fn render(site: &Site<'_>) -> Option<Page> {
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
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-reference" class="tc-access">
            <div class="tc-title">
                <div><small>"API documentation · "(&doc.version)</small><h1>(&doc.title)</h1></div>
                <a class="tc-button" href="/openapi.json">"OpenAPI JSON"</a>
            </div>
            <details><summary>"Usage and data formats"</summary><p>(&doc.description)</p></details>
            <nav class="tc-tabs" aria-label="API reference">
                <a href="/api-docs" aria-current=((!models).to_string())>"Endpoints · "(doc.endpoints.len())</a>
                <a href="?section=models" aria-current=(models.to_string())>"Models · "(doc.schemas.len())</a>
            </nav>
            <form method="get" action="/api-docs" class="tc-controls tc-lookup">
                if models{<input type="hidden" name="section" value="models">}
                <label>(if models{"Find a model"}else{"Find an endpoint"})
                    <input type="search" name="q" value=(filter) placeholder=(if models{"Type name"}else{"Path, parameter, keyword…"})>
                </label>
                if !models{
                    <label>"Category"<select name="tag">
                        <option value="">"All categories"</option>
                        for category in &doc.tags{
                            <option selected=(category.name==tag) value=(&category.name)>(&category.name)</option>
                        }
                    </select></label>
                }
                <button type="submit">"Search"</button>
                if selected_tag.is_some()||!filter.is_empty(){<a href=(if models{"?section=models"}else{"/api-docs"})>"Clear"</a>}
            </form>
            if count==0{
                <p role="status" class="tc-note">"No matches. Try a different search."</p>
            }else{
                <div class="tc-api-layout">
                    <nav id="tc-api-index" aria-label=(if models{"Data models"}else{"API endpoints"})>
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
                        <a href=(format!("{index}#tc-api-index")) class="tc-back-index">"↑ Browse "(count)(if models{" models"}else{" endpoints"})</a>
                        if let Some(op)=chosen{operation(doc:doc,op:op)}
                        else if let Some((name,model))=model{
                            <h2>(name)</h2>
                            schema_view(doc:doc,schema:model,current:name)
                        }else{<p role="status">"No matching reference. Select another entry."</p>}
                    </div>
                </div>
            }
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(
        "API Documentation".into(),
        "Browse Ultros market endpoints, inspect response models and try public requests.".into(),
        content,
    ))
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
