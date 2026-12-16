//! The public API reference shared by the hydrated and server-rendered views.
//! Pure OpenAPI parsing, display types and examples. No requests are run here.
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Characters percent-encoded when substituting path template parameters.
/// Keeps unreserved characters plus `,` (for comma-separated `itemids`) literal
/// so generated URLs and `curl` commands stay readable.
const PATH_PARAM_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'\\')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

#[derive(Clone, Debug, PartialEq)]
pub struct OpenApiDoc {
    pub title: String,
    pub version: String,
    pub description: String,
    pub base_url: String,
    pub tags: Vec<TagDoc>,
    pub endpoints: Vec<EndpointDoc>,
    pub schemas: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagDoc {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EndpointDoc {
    pub id: String,
    pub method: String,
    pub is_websocket: bool,
    pub path: String,
    pub tag: String,
    pub summary: String,
    pub description: String,
    pub params: Vec<ParamDoc>,
    pub request_body: Option<RequestBodyDoc>,
    pub responses: Vec<ResponseDoc>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamDoc {
    pub name: String,
    pub location: String,
    pub required: bool,
    pub description: String,
    pub type_label: String,
    pub enum_values: Vec<String>,
    pub default_value: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequestBodyDoc {
    pub required: bool,
    pub description: String,
    pub content_type: String,
    pub schema: Option<Value>,
    pub example_json: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResponseDoc {
    pub status: String,
    pub description: String,
    pub content_type: Option<String>,
    pub schema: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyRow {
    pub name: String,
    pub type_label: String,
    pub required: bool,
    pub description: String,
}

impl OpenApiDoc {
    pub fn from_value(spec: &Value) -> Result<Self, String> {
        let obj = spec
            .as_object()
            .ok_or_else(|| "OpenAPI response was not a JSON object".to_string())?;
        let info = obj.get("info").and_then(Value::as_object);
        let title = info
            .and_then(|m| m.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("Ultros Market API")
            .to_string();
        let version = info
            .and_then(|m| m.get("version"))
            .and_then(Value::as_str)
            .unwrap_or("v1")
            .to_string();
        let description = info
            .and_then(|m| m.get("description"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let base_url = obj
            .get("servers")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|srv| srv.get("url"))
            .and_then(Value::as_str)
            .unwrap_or("https://ultros.app")
            .trim_end_matches('/')
            .to_string();

        let schemas: BTreeMap<String, Value> = obj
            .get("components")
            .and_then(|c| c.get("schemas"))
            .and_then(Value::as_object)
            .map(|map| map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();

        let mut tags: Vec<TagDoc> = obj
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let name = item.get("name")?.as_str()?.to_string();
                        let description = item
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        Some(TagDoc { name, description })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut endpoints = Vec::new();
        if let Some(paths) = obj.get("paths").and_then(Value::as_object) {
            for (path, path_item) in paths {
                let Some(path_obj) = path_item.as_object() else {
                    continue;
                };
                for method in ["get", "post", "put", "patch", "delete"] {
                    let Some(op) = path_obj.get(method).and_then(Value::as_object) else {
                        continue;
                    };
                    let method_upper = method.to_ascii_uppercase();
                    let tag = op
                        .get("tags")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(Value::as_str)
                        .unwrap_or("General")
                        .to_string();
                    if !tags.iter().any(|t| t.name == tag) {
                        tags.push(TagDoc {
                            name: tag.clone(),
                            description: String::new(),
                        });
                    }
                    let summary = op
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let op_description = op
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let id = op
                        .get("operationId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("{method}-{path}"));
                    let params = op
                        .get("parameters")
                        .and_then(Value::as_array)
                        .map(|arr| arr.iter().filter_map(parse_param).collect())
                        .unwrap_or_default();
                    let request_body = op
                        .get("requestBody")
                        .and_then(|rb| parse_request_body(rb, &schemas));
                    let responses = op
                        .get("responses")
                        .and_then(Value::as_object)
                        .map(|map| {
                            map.iter()
                                .map(|(status, val)| parse_response(status, val))
                                .collect()
                        })
                        .unwrap_or_default();
                    let is_websocket = path == "/api/v1/realtime/events";
                    endpoints.push(EndpointDoc {
                        id,
                        method: method_upper,
                        is_websocket,
                        path: path.clone(),
                        tag,
                        summary,
                        description: op_description,
                        params,
                        request_body,
                        responses,
                    });
                }
            }
        }

        // Preserve tag order from top-level `tags`, sorting endpoints cleanly within each tag.
        let tag_rank: BTreeMap<&str, usize> = tags
            .iter()
            .enumerate()
            .map(|(idx, t)| (t.name.as_str(), idx))
            .collect();
        endpoints.sort_by(|a, b| {
            let ra = tag_rank.get(a.tag.as_str()).copied().unwrap_or(usize::MAX);
            let rb = tag_rank.get(b.tag.as_str()).copied().unwrap_or(usize::MAX);
            ra.cmp(&rb)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.method.cmp(&b.method))
        });

        Ok(Self {
            title,
            version,
            description,
            base_url,
            tags,
            endpoints,
            schemas,
        })
    }
}

fn parse_param(value: &Value) -> Option<ParamDoc> {
    let obj = value.as_object()?;
    let name = obj.get("name")?.as_str()?.to_string();
    let location = obj
        .get("in")
        .and_then(Value::as_str)
        .unwrap_or("query")
        .to_string();
    let required = obj
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(location == "path");
    let description = obj
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let schema = obj.get("schema");
    let type_label = schema
        .map(summarize_schema_type)
        .unwrap_or_else(|| "string".to_string());
    let enum_values = schema
        .and_then(|s| s.get("enum"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    Value::Bool(b) => Some(b.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let default_value = schema.and_then(|s| s.get("default")).map(scalar_to_string);
    Some(ParamDoc {
        name,
        location,
        required,
        description,
        type_label,
        enum_values,
        default_value,
    })
}

fn parse_request_body(value: &Value, schemas: &BTreeMap<String, Value>) -> Option<RequestBodyDoc> {
    let obj = value.as_object()?;
    let required = obj
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let description = obj
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let content = obj.get("content").and_then(Value::as_object)?;
    let (content_type, media) = content
        .get_key_value("application/json")
        .or_else(|| content.iter().next())?;
    let schema = media.get("schema").cloned();
    let example_json = media
        .get("example")
        .and_then(|value| serde_json::to_string_pretty(value).ok())
        .unwrap_or_else(|| default_request_body(schema.as_ref(), schemas));
    Some(RequestBodyDoc {
        required,
        description,
        content_type: content_type.clone(),
        schema,
        example_json,
    })
}

fn parse_response(status: &str, value: &Value) -> ResponseDoc {
    let description = value
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (content_type, schema) = value
        .get("content")
        .and_then(Value::as_object)
        .and_then(|content| {
            content
                .get_key_value("application/json")
                .or_else(|| content.iter().next())
        })
        .map(|(ct, media)| (Some(ct.clone()), media.get("schema").cloned()))
        .unwrap_or((None, None));
    ResponseDoc {
        status: status.to_string(),
        description,
        content_type,
        schema,
    }
}

fn scalar_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

pub fn extract_ref_name(schema: &Value) -> Option<&str> {
    schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| r.strip_prefix("#/components/schemas/"))
}

pub fn summarize_schema_type(schema: &Value) -> String {
    if let Some(name) = extract_ref_name(schema) {
        return name.to_string();
    }
    if let Some(one_of) = schema.get("oneOf").and_then(Value::as_array) {
        let parts: Vec<String> = one_of.iter().map(summarize_schema_type).collect();
        return parts.join(" | ");
    }
    if let Some(any_of) = schema.get("anyOf").and_then(Value::as_array) {
        let parts: Vec<String> = any_of.iter().map(summarize_schema_type).collect();
        return parts.join(" | ");
    }
    if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
        if all_of.len() == 1 {
            return summarize_schema_type(&all_of[0]);
        }
        let parts: Vec<String> = all_of.iter().map(summarize_schema_type).collect();
        return parts.join(" & ");
    }
    if let Some(type_val) = schema.get("type") {
        match type_val {
            Value::String(t) => return format_typed_schema(t, schema),
            Value::Array(arr) => {
                let mut non_null = Vec::new();
                let mut nullable = false;
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if s == "null" {
                            nullable = true;
                        } else {
                            non_null.push(format_typed_schema(s, schema));
                        }
                    }
                }
                let base = if non_null.is_empty() {
                    "null".to_string()
                } else {
                    non_null.join(" | ")
                };
                return if nullable { format!("{base}?") } else { base };
            }
            _ => {}
        }
    }
    if schema.get("enum").is_some() {
        return "enum".to_string();
    }
    "any".to_string()
}

fn format_typed_schema(ty: &str, schema: &Value) -> String {
    match ty {
        "array" => {
            if let Some(prefix) = schema.get("prefixItems").and_then(Value::as_array) {
                let elems: Vec<String> = prefix.iter().map(summarize_schema_type).collect();
                return format!("({})", elems.join(", "));
            }
            if let Some(items) = schema.get("items") {
                return format!("{}[]", summarize_schema_type(items));
            }
            "array".to_string()
        }
        "object" => {
            if let Some(add_props) = schema.get("additionalProperties")
                && add_props.is_object()
            {
                return format!("map<string, {}>", summarize_schema_type(add_props));
            }
            "object".to_string()
        }
        "integer" | "number" | "string" => {
            if let Some(fmt) = schema.get("format").and_then(Value::as_str) {
                format!("{ty} ({fmt})")
            } else {
                ty.to_string()
            }
        }
        other => other.to_string(),
    }
}

pub fn resolve_schema<'a>(
    schema: &'a Value,
    schemas: &'a BTreeMap<String, Value>,
    visited: &mut BTreeSet<String>,
) -> (&'a Value, Option<String>) {
    if let Some(name) = extract_ref_name(schema)
        && visited.insert(name.to_string())
        && let Some(target) = schemas.get(name)
    {
        return (target, Some(name.to_string()));
    }
    if let Some(all_of) = schema.get("allOf").and_then(Value::as_array)
        && all_of.len() == 1
    {
        return resolve_schema(&all_of[0], schemas, visited);
    }
    (schema, None)
}

pub fn extract_properties(schema: &Value) -> Vec<PropertyRow> {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let required: BTreeSet<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    props
        .iter()
        .map(|(name, prop_schema)| PropertyRow {
            name: name.clone(),
            type_label: summarize_schema_type(prop_schema),
            required: required.contains(name.as_str()),
            description: prop_schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        })
        .collect()
}

pub fn extract_enum_values(schema: &Value) -> Vec<String> {
    schema
        .get("enum")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(scalar_to_string).collect())
        .unwrap_or_default()
}

pub fn default_param_value(path: &str, param: &ParamDoc) -> String {
    if param.location == "path" {
        return match param.name.as_str() {
            "world" => "Gilgamesh".to_string(),
            "itemid" => "46010".to_string(),
            "itemids" => "46010,44178".to_string(),
            "query" => "Retainer".to_string(),
            "id" => "1".to_string(),
            _ => String::new(),
        };
    }
    if param.required {
        if path == "/api/v1/search" && param.name == "q" {
            return "Shamshir".to_string();
        }
        if let Some(first) = param.enum_values.first() {
            return first.clone();
        }
        if let Some(default) = &param.default_value {
            return default.clone();
        }
    }
    String::new()
}

fn default_request_body(schema: Option<&Value>, schemas: &BTreeMap<String, Value>) -> String {
    let Some(schema) = schema else {
        return "{}".to_string();
    };
    let mut visited = BTreeSet::new();
    let (resolved, _) = resolve_schema(schema, schemas, &mut visited);
    let mut obj = serde_json::Map::new();
    for prop in extract_properties(resolved) {
        if !prop.required {
            continue;
        }
        let sample = if prop.type_label.ends_with("[]") {
            Value::Array(vec![])
        } else if prop.type_label.starts_with("integer") || prop.type_label.starts_with("number") {
            Value::from(0)
        } else if prop.type_label.starts_with("boolean") {
            Value::from(false)
        } else {
            Value::String(String::new())
        };
        obj.insert(prop.name, sample);
    }
    serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_else(|_| "{}".to_string())
}

pub fn build_request_path(
    path_template: &str,
    params: &[ParamDoc],
    values: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut rendered = path_template.to_string();
    let mut query_pairs: Vec<(String, String)> = Vec::new();
    for param in params {
        let raw = values
            .get(&param.name)
            .map(|s| s.trim())
            .unwrap_or_default();
        if param.location == "path" {
            if raw.is_empty() {
                return Err(format!("Missing required path parameter `{}`", param.name));
            }
            if matches!(raw, "." | "..") {
                return Err(format!("Invalid path parameter `{}`", param.name));
            }
            let encoded = utf8_percent_encode(raw, PATH_PARAM_ENCODE_SET).to_string();
            rendered = rendered.replace(&format!("{{{}}}", param.name), &encoded);
        } else if param.location == "query" {
            if raw.is_empty() {
                if param.required {
                    return Err(format!("Missing required query parameter `{}`", param.name));
                }
                continue;
            }
            query_pairs.push((param.name.clone(), raw.to_string()));
        }
    }
    if !query_pairs.is_empty() {
        rendered.push('?');
        for (idx, (key, val)) in query_pairs.into_iter().enumerate() {
            if idx > 0 {
                rendered.push('&');
            }
            let enc_k = utf8_percent_encode(&key, NON_ALPHANUMERIC).to_string();
            let enc_v = utf8_percent_encode(&val, NON_ALPHANUMERIC).to_string();
            rendered.push_str(&enc_k);
            rendered.push('=');
            rendered.push_str(&enc_v);
        }
    }
    Ok(rendered)
}

fn shell_single_quote(input: &str) -> String {
    format!("'{}'", input.replace('\'', "'\\''"))
}

pub fn build_curl_command(
    base_url: &str,
    method: &str,
    request_path: &str,
    body: Option<&str>,
) -> String {
    let url = format!("{}{}", base_url.trim_end_matches('/'), request_path);
    if method == "POST" {
        let mut cmd = format!(
            "curl -s -X POST {} \\\n  -H 'Content-Type: application/json'",
            shell_single_quote(&url)
        );
        if let Some(body) = body.map(str::trim).filter(|s| !s.is_empty()) {
            let compact = serde_json::from_str::<Value>(body)
                .and_then(|v| serde_json::to_string(&v))
                .unwrap_or_else(|_| body.to_string());
            cmd.push_str(&format!(" \\\n  -d {}", shell_single_quote(&compact)));
        }
        cmd
    } else {
        format!("curl -s {}", shell_single_quote(&url))
    }
}

pub fn build_websocket_example(base_url: &str, path: &str) -> String {
    let ws_base = base_url
        .trim_end_matches('/')
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    format!(
        "const ws = new WebSocket(\"{ws_base}{path}\");\n\
         ws.onopen = () => {{\n\
         \x20 ws.send(JSON.stringify({{\n\
         \x20   AddSubscribe: {{\n\
         \x20     msg_type: \"Listings\",\n\
         \x20     filter: {{ Item: 46010 }}\n\
         \x20   }}\n\
         \x20 }}));\n\
         }};\n\
         ws.onmessage = (event) => console.log(JSON.parse(event.data));"
    )
}

pub fn endpoint_matches_filter(
    endpoint: &EndpointDoc,
    query: &str,
    selected_tag: Option<&str>,
) -> bool {
    if let Some(tag) = selected_tag
        && endpoint.tag != tag
    {
        return false;
    }
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    endpoint.path.to_ascii_lowercase().contains(&q)
        || endpoint.summary.to_ascii_lowercase().contains(&q)
        || endpoint.description.to_ascii_lowercase().contains(&q)
        || endpoint.method.to_ascii_lowercase().contains(&q)
        || endpoint.tag.to_ascii_lowercase().contains(&q)
        || endpoint
            .params
            .iter()
            .any(|p| p.name.to_ascii_lowercase().contains(&q))
}
