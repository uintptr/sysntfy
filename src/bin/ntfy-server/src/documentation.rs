//! The documentation of all requests, as a page and for programs. Both are made from `openapi.yaml`.
//!
//! `OpenAPI` is the standard format for this: <https://spec.openapis.org/oas/v3.1.1.html>. This only
//! reads the fields that the page shows.

use anyhow::Context;
use build_info::VERSION;
use indexmap::IndexMap;
use maud::{DOCTYPE, Html, html};
use pulldown_cmark::Parser;
use serde::Deserialize;
use serde_json::Value;

// The compiler puts the content of these files into the program.
const SOURCE: &str = include_str!("../openapi.yaml");
/// Address of the server in the examples.
const EXAMPLE_ADDRESS: &str = "https://ntfy.example.com";
/// What the page needs, so that it also works without the internet: name, media type and content.
const FILES: [(&str, &str, &[u8]); 6] = [
    (
        "pico.css",
        "text/css; charset=utf-8",
        include_bytes!("../web/pico.classless.min.css"),
    ),
    (
        "style.css",
        "text/css; charset=utf-8",
        include_bytes!("../web/style.css"),
    ),
    (
        "script.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../web/script.js"),
    ),
    (
        "space-grotesk.woff2",
        "font/woff2",
        include_bytes!("../web/space-grotesk.woff2"),
    ),
    (
        "hanken-grotesk.woff2",
        "font/woff2",
        include_bytes!("../web/hanken-grotesk.woff2"),
    ),
    (
        "icon.svg",
        "image/svg+xml",
        include_bytes!("../../../../assets/ntfy.svg"),
    ),
];

#[derive(Deserialize)]
struct Document {
    info: Info,
    tags: Vec<Tag>,
    /// By path and method. Unlike a `HashMap`, this keeps the order of the file, as `dict` does.
    paths: IndexMap<String, IndexMap<String, Operation>>,
    components: Components,
}

#[derive(Deserialize)]
struct Info {
    title: String,
    summary: String,
    description: String,
    #[serde(rename = "x-codeSamples")]
    samples: Vec<Sample>,
}

/// A group of requests.
#[derive(Deserialize)]
struct Tag {
    name: String,
    description: String,
}

#[derive(Deserialize)]
struct Components {
    parameters: IndexMap<String, Parameter>,
    responses: IndexMap<String, Response>,
    schemas: IndexMap<String, Schema>,
}

/// What a request does.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Operation {
    tags: Vec<String>,
    /// Its name for programs, and here also the anchor in the page.
    #[serde(rename = "operationId")]
    id: String,
    summary: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    parameters: Vec<Reference>,
    request_body: Option<Body>,
    responses: IndexMap<String, Response>,
    #[serde(default, rename = "x-also")]
    also: Vec<String>,
    #[serde(default, rename = "x-codeSamples")]
    samples: Vec<Sample>,
}

/// Something that is in `components`.
#[derive(Deserialize)]
struct Reference {
    #[serde(rename = "$ref")]
    target: String,
}

#[derive(Deserialize)]
struct Parameter {
    name: String,
    #[serde(rename = "in")]
    place: Place,
    #[serde(default)]
    required: bool,
    description: String,
    schema: Schema,
    example: Option<Value>,
    #[serde(default, rename = "x-aliases")]
    aliases: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Place {
    Path,
    Query,
}

#[derive(Deserialize)]
struct Body {
    content: IndexMap<String, Media>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Response {
    #[serde(rename = "$ref")]
    target: Option<String>,
    description: String,
    content: IndexMap<String, Media>,
}

#[derive(Deserialize)]
struct Media {
    schema: Option<Schema>,
    /// Only texts have examples here, since those of requests are in `samples`.
    example: Option<String>,
}

/// Which values something can have.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Schema {
    #[serde(rename = "$ref")]
    target: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    description: String,
    items: Option<Box<Self>>,
    #[serde(rename = "enum")]
    values: Vec<String>,
    default: Option<Value>,
    required: Vec<String>,
    properties: IndexMap<String, Self>,
}

/// An example for a request.
#[derive(Deserialize)]
struct Sample {
    source: String,
}

/// A request with its address.
struct Route<'a> {
    method: String,
    path: &'a str,
    operation: &'a Operation,
    parameters: Vec<&'a Parameter>,
}

/// One row of a table with arguments or fields.
struct Row<'a> {
    name: String,
    aliases: &'a [String],
    is_required: bool,
    schema: &'a Schema,
    description: &'a str,
    example: Option<&'a Value>,
}

/// The documentation, ready to be sent.
pub struct Documentation {
    page: String,
    openapi: String,
}

/// The name at the end of a reference, such as "Event" in "#/components/schemas/Event".
fn target_name(target: &str) -> &str {
    target.rsplit('/').next().unwrap_or(target)
}

/// Turn Markdown, which `OpenAPI` has in descriptions, into HTML.
fn markdown(text: &str) -> Html {
    let mut html = String::with_capacity(text.len());
    pulldown_cmark::html::push_html(&mut html, Parser::new(text));
    // XSS-SAFETY: the text is from `openapi.yaml`, and never from a request.
    Html::from_already_escaped(html)
}

/// A value as in a request, so a text has no quotes.
fn plain(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// Put the address of this server into all examples, wherever they are.
fn fill_in(value: &mut Value, address: &str) {
    match value {
        Value::String(text) if text.contains(EXAMPLE_ADDRESS) => {
            *text = text.replace(EXAMPLE_ADDRESS, address);
        }
        Value::Array(items) => items.iter_mut().for_each(|item| fill_in(item, address)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| fill_in(field, address)),
        Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null => {}
    }
}

// In `html!`, parentheses insert a value, and escape it unless it is `Html`.
fn render_kind(schema: &Schema) -> Html {
    if let Some(target) = &schema.target {
        let name = target_name(target);
        return html! { a href={ "#" (name) } { (name) } };
    }
    if let Some(items) = &schema.items {
        return html! { "list of " (render_kind(items)) };
    }
    html! { (schema.kind) }
}

fn render_rows(rows: &[Row<'_>]) -> Html {
    html! {
        table {
            @for row in rows {
                tr {
                    th scope="row" {
                        code { (row.name) }
                        @if row.is_required { small { "required" } }
                        @if !row.aliases.is_empty() { small { "or " (row.aliases.join(", ")) } }
                    }
                    td { span.kind { (render_kind(row.schema)) } }
                    td {
                        (markdown(row.description))
                        @if !row.schema.values.is_empty() {
                            small { "Values: " (row.schema.values.join(", ")) }
                        }
                        @if let Some(default) = &row.schema.default {
                            small { "Without it: " (plain(default)) }
                        }
                        @if let Some(example) = row.example {
                            small { "Example: " code { (plain(example)) } }
                        }
                    }
                }
            }
        }
    }
}

fn render_samples(samples: &[Sample], address: &str) -> Html {
    html! {
        @for sample in samples {
            pre { code { (sample.source.replace(EXAMPLE_ADDRESS, address).trim_end()) } }
        }
    }
}

/// What a request or a response consists of.
fn render_content(content: &IndexMap<String, Media>) -> Html {
    html! {
        @for (index, (media_type, media)) in content.iter().enumerate() {
            @if index > 0 { ", " }
            @match &media.schema {
                Some(schema) if media_type == "application/json" => {
                    (render_kind(schema)) " as JSON"
                }
                _ => { (media_type) }
            }
        }
    }
}

impl Route<'_> {
    fn query(&self) -> impl Iterator<Item = &Parameter> {
        self.parameters
            .iter()
            .copied()
            .filter(|parameter| parameter.place == Place::Query)
    }

    fn has(&self, parameter: &Parameter) -> bool {
        self.query().any(|known| std::ptr::eq(known, parameter))
    }

    /// The arguments. If another request before this one has all of them, this only says so.
    fn render_arguments(&self, routes: &[Self]) -> Html {
        let id = &self.operation.id;
        let earlier = routes
            .iter()
            .take_while(|route| route.operation.id != *id)
            .find(|route| self.query().all(|parameter| route.has(parameter)))
            .filter(|_| self.query().next().is_some());
        let rows: Vec<Row<'_>> = self
            .parameters
            .iter()
            .filter(|parameter| earlier.is_none() || parameter.place == Place::Path)
            .map(|parameter| Row {
                name: match parameter.place {
                    Place::Path => format!("{{{}}}", parameter.name),
                    Place::Query => parameter.name.clone(),
                },
                aliases: &parameter.aliases,
                is_required: parameter.required,
                schema: &parameter.schema,
                description: &parameter.description,
                example: parameter.example.as_ref(),
            })
            .collect();
        html! {
            @if !rows.is_empty() {
                h4 { "Arguments" }
                (render_rows(&rows))
            }
            @if let Some(earlier) = earlier {
                @let missing = earlier.query().filter(|parameter| !self.has(parameter));
                p {
                    "All arguments of "
                    a href={ "#" (earlier.operation.id) } { (earlier.operation.summary) }
                    " work here too"
                    @for parameter in missing { ", except for " code { (parameter.name) } }
                    "."
                }
            }
        }
    }

    fn render_responses(&self, components: &Components) -> Html {
        html! {
            h4 { "Response" }
            table {
                @for (status, response) in &self.operation.responses {
                    @let response = response
                        .target
                        .as_deref()
                        .and_then(|target| components.responses.get(target_name(target)))
                        .unwrap_or(response);
                    tr {
                        th scope="row" {
                            code { @if status == "default" { "4xx, 5xx" } @else { (status) } }
                        }
                        td { span.kind { (render_content(&response.content)) } }
                        td { (markdown(&response.description)) }
                    }
                }
            }
            @for media in self.operation.responses.values().flat_map(|one| one.content.values()) {
                @if let Some(example) = &media.example {
                    pre { code { (example.trim_end()) } }
                }
            }
        }
    }

    fn render(&self, routes: &[Self], components: &Components, address: &str) -> Html {
        let operation = self.operation;
        html! {
            article id=(operation.id) {
                h3 { (operation.summary) }
                p.route { code { b class=(self.method) { (self.method) } " " (self.path) } }
                @if !operation.also.is_empty() {
                    p.also {
                        "The same: "
                        @for (index, also) in operation.also.iter().enumerate() {
                            @if index > 0 { ", " }
                            code { (also) }
                        }
                    }
                }
                (markdown(&operation.description))
                (render_samples(&operation.samples, address))
                (self.render_arguments(routes))
                @if let Some(body) = &operation.request_body {
                    h4 { "Body" }
                    p { (render_content(&body.content)) }
                }
                (self.render_responses(components))
            }
        }
    }
}

fn render_object(name: &str, schema: &Schema) -> Html {
    let rows: Vec<Row<'_>> = schema
        .properties
        .iter()
        .map(|(name, property)| Row {
            name: name.clone(),
            aliases: &[],
            is_required: schema.required.contains(name),
            schema: property,
            description: &property.description,
            example: None,
        })
        .collect();
    html! {
        article id=(name) {
            h3 { (name) }
            (markdown(&schema.description))
            (render_rows(&rows))
        }
    }
}

impl Document {
    /// All requests, with their arguments.
    fn routes(&self) -> Vec<Route<'_>> {
        self.paths
            .iter()
            .flat_map(|(path, operations)| {
                operations.iter().map(move |(method, operation)| Route {
                    method: method.to_uppercase(),
                    path,
                    operation,
                    parameters: operation
                        .parameters
                        .iter()
                        .filter_map(|parameter| {
                            self.components
                                .parameters
                                .get(target_name(&parameter.target))
                        })
                        .collect(),
                })
            })
            .collect()
    }

    fn render(&self, address: &str) -> Html {
        let routes = self.routes();
        let group = |tag: &Tag| {
            let name = tag.name.clone();
            routes
                .iter()
                .filter(move |route| route.operation.tags.contains(&name))
        };
        let anchor = |tag: &Tag| tag.name.replace(' ', "-");
        html! {
            (DOCTYPE)
            html lang="en" {
                head {
                    meta charset="utf-8";
                    meta name="viewport" content="width=device-width, initial-scale=1";
                    title { (self.info.title) }
                    link rel="icon" href="/documentation/icon.svg";
                    link rel="stylesheet" href="/documentation/pico.css";
                    link rel="stylesheet" href="/documentation/style.css";
                    script src="/documentation/script.js" {}
                }
                body {
                    header {
                        div {
                            h1 { (self.info.title) }
                            p { (self.info.summary) }
                            (markdown(&self.info.description))
                            footer {
                                button #theme type="button" { "Light or dark" }
                                a href="/openapi.json" { "OpenAPI" }
                                span { "Version " (VERSION) }
                            }
                        }
                        div.bubble { (render_samples(&self.info.samples, address)) }
                    }
                    div.columns {
                        nav aria-label="Requests" {
                            @for tag in &self.tags {
                                a href={ "#" (anchor(tag)) } { (tag.name) }
                                ul {
                                    @for Route { operation, .. } in group(tag) {
                                        li {
                                            a href={ "#" (operation.id) } {
                                                (operation.summary)
                                            }
                                        }
                                    }
                                }
                            }
                            a href="#Objects" { "Objects" }
                            ul {
                                @for name in self.components.schemas.keys() {
                                    li { a href={ "#" (name) } { (name) } }
                                }
                            }
                        }
                        main {
                            @for tag in &self.tags {
                                section id=(anchor(tag)) {
                                    h2 { (tag.name) }
                                    (markdown(&tag.description))
                                    @for route in group(tag) {
                                        (route.render(&routes, &self.components, address))
                                    }
                                }
                            }
                            section #Objects {
                                h2 { "Objects" }
                                p { "What requests and responses in JSON consist of." }
                                @for (name, schema) in &self.components.schemas {
                                    (render_object(name, schema))
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

impl Documentation {
    /// Prepare the documentation.
    ///
    /// # Arguments
    ///
    /// * `address` - Address of this server for the examples, or nothing if it is not known
    ///
    /// # Errors
    ///
    /// Returns an error if `openapi.yaml` is not right, which the tests would find
    pub fn new<S>(address: S) -> anyhow::Result<Self>
    where
        S: AsRef<str>,
    {
        let address = Some(address.as_ref()).filter(|address| !address.is_empty());
        let document: Document = serde_saphyr::from_str(SOURCE).context("openapi.yaml")?;
        // Programs get everything, and not only what the page shows.
        let mut openapi: Value = serde_saphyr::from_str(SOURCE).context("openapi.yaml")?;
        if let Some(version) = openapi.pointer_mut("/info/version") {
            *version = VERSION.into();
        }
        // A program that only has the file does not know where it is from.
        if let Some(address) = address {
            fill_in(&mut openapi, address);
            if let Some(url) = openapi.pointer_mut("/servers/0/url") {
                *url = address.into();
            }
        }
        Ok(Self {
            page: document
                .render(address.unwrap_or(EXAMPLE_ADDRESS))
                .into_string(),
            openapi: openapi.to_string(),
        })
    }

    /// The page, in HTML.
    pub fn page(&self) -> &str {
        &self.page
    }

    /// The documentation for programs, in JSON.
    pub fn openapi(&self) -> &str {
        &self.openapi
    }
}

/// Get a file that the page needs.
///
/// # Arguments
///
/// * `name` - Its name
///
/// # Returns
///
/// Its media type and content, if there is such a file
pub fn file<S>(name: S) -> Option<(&'static str, &'static [u8])>
where
    S: AsRef<str>,
{
    FILES
        .into_iter()
        .find(|(known, ..)| *known == name.as_ref())
        .map(|(_, media_type, content)| (media_type, content))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::{Api, Reply},
        devices::Devices,
        event::{Action, Attachment, Event, Kind},
        hub::{Hub, Outlets},
        icons::tests::{Folder, picture},
        request::Request,
        store::Store,
    };
    use image::ImageFormat;
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::Arc,
    };

    fn document() -> Document {
        serde_saphyr::from_str(SOURCE).unwrap()
    }

    /// The address of a request, with all examples that the documentation has for its arguments.
    fn target(route: &Route<'_>, path: &str) -> String {
        let mut path = path.to_owned();
        let mut query = form_urlencoded::Serializer::new(String::new());
        for parameter in &route.parameters {
            let Some(example) = parameter.example.as_ref().map(plain) else {
                continue;
            };
            match parameter.place {
                Place::Path => path = path.replace(&format!("{{{}}}", parameter.name), &example),
                Place::Query => {
                    query.append_pair(&parameter.name, &example);
                }
            }
        }
        format!("{path}?{}", query.finish())
    }

    /// The JSON in an example, which is between single quotes at its end.
    fn json_body(samples: &[Sample]) -> Option<&str> {
        let (_, body) = samples.first()?.source.trim_end().split_once("-d '")?;
        body.strip_suffix('\'')
    }

    #[test]
    fn every_request_works_as_documented() {
        let folder = Folder::new("documentation");
        let hub = Hub::new(Store::in_memory(), 1_000_000, Outlets::default()).unwrap();
        let devices = Some(Arc::new(Devices::in_memory()));
        let documentation = Documentation::new("").unwrap();
        let api = Api::new(hub, devices, Some(folder.icons()), documentation);
        let png = picture(ImageFormat::Png, 1, 1);
        let document = document();

        for route in document.routes() {
            let same = route.operation.also.iter().map(|also| {
                let (method, path) = also.split_once(' ').unwrap();
                (method, path)
            });
            for (method, path) in [(route.method.as_str(), route.path)]
                .into_iter()
                .chain(same)
            {
                // One of the requests deletes it.
                std::fs::write(folder.0.join("backups.png"), &png).unwrap();
                let address = target(&route, path);
                let mut request = Request::new(method, &address, Vec::new());
                request.body = if route.operation.id == "setIcon" {
                    png.clone()
                } else {
                    json_body(&route.operation.samples)
                        .unwrap_or_default()
                        .into()
                };
                match api.reply(request) {
                    // The question in the example does not exist.
                    Reply::Json(404, body) if route.operation.id == "answer" => {
                        assert!(body.contains("question not found"), "{body}");
                    }
                    Reply::Json(status, body) => {
                        assert_eq!(status, 200, "{method} {address}: {body}");
                    }
                    Reply::Lines(_) | Reply::Text(_) | Reply::File(..) => {}
                    Reply::Stream(_) => panic!("{method} {address} does not end"),
                }
            }
        }
    }

    /// All names of each argument that the code asks for, such as `["x-title", "title", "t"]`.
    ///
    /// There is no list of them, so this looks for it in the code itself.
    fn names_in(code: &str) -> BTreeSet<BTreeSet<&str>> {
        let code = code.split("#[cfg(test)]").next().unwrap();
        code.split('[')
            .filter_map(|rest| rest.split(']').next())
            // What is between quotes is every second part.
            .map(|list| list.split('"').skip(1).step_by(2).collect())
            .filter(|names: &BTreeSet<&str>| names.iter().any(|name| name.starts_with("x-")))
            .collect()
    }

    #[test]
    fn all_arguments_are_documented() {
        let document = document();
        let routes = document.routes();
        // The server only asks for these to refuse them.
        let unsupported = ["x-email", "x-call", "x-template"];

        for (id, code) in [
            ("publish", include_str!("publish.rs")),
            ("listen", include_str!("api.rs")),
        ] {
            let route = routes.iter().find(|route| route.operation.id == id);
            let documented: BTreeSet<BTreeSet<&str>> = route
                .unwrap()
                .query()
                .map(|parameter| {
                    let aliases = parameter.aliases.iter().map(String::as_str);
                    aliases.chain([parameter.name.as_str()]).collect()
                })
                .collect();
            let mut names = names_in(code);
            names.retain(|names| unsupported.iter().all(|name| !names.contains(name)));

            assert!(names.len() > 5, "{names:?}");
            assert_eq!(documented, names);
        }
    }

    /// The fields of something in JSON.
    fn fields<T>(value: &T) -> BTreeSet<String>
    where
        T: serde::Serialize,
    {
        let value = serde_json::to_value(value).unwrap();
        value.as_object().unwrap().keys().cloned().collect()
    }

    #[test]
    fn all_fields_are_documented() {
        let some = || "x".to_owned();
        let action = Action {
            id: some(),
            kind: some(),
            label: some(),
            clear: true,
            url: some(),
            method: some(),
            headers: BTreeMap::from([(some(), some())]),
            body: some(),
            intent: some(),
            extras: BTreeMap::from([(some(), some())]),
            value: some(),
            choices: vec![some()],
            multiple: true,
            text: true,
            timeout: Some(1),
            deadline: Some(1),
        };
        let attachment = Attachment {
            name: some(),
            media_type: some(),
            size: Some(1),
            expires: Some(1),
            url: some(),
        };
        // Without `..`, the compiler complains here about a new field.
        let event = Event {
            id: some(),
            sequence_id: Some(some()),
            time: 1,
            expires: Some(1),
            kind: Kind::Message,
            topic: some(),
            title: some(),
            message: some(),
            priority: Some(1),
            tags: vec![some()],
            click: some(),
            icon: some(),
            actions: vec![action.clone()],
            attachment: Some(attachment.clone()),
            content_type: some(),
        };
        let document = document();
        let documented = |name: &str| {
            let properties = document
                .components
                .schemas
                .get(name)
                .unwrap()
                .properties
                .keys();
            properties.cloned().collect::<BTreeSet<String>>()
        };

        assert_eq!(documented("Event"), fields(&event));
        assert_eq!(documented("Action"), fields(&action));
        assert_eq!(documented("Attachment"), fields(&attachment));
        // A message in JSON has the same arguments as others, and the topic.
        let routes = document.routes();
        let arguments = routes.first().unwrap().query();
        let arguments = arguments.map(|parameter| parameter.name.replace('-', "_"));
        assert_eq!(
            documented("Message"),
            arguments.chain(["topic".to_owned()]).collect()
        );
    }

    #[test]
    fn the_page_has_everything_and_its_links_work() {
        let documentation = Documentation::new("https://a.com").unwrap();
        let page = documentation.page();

        for route in document().routes() {
            assert!(page.contains(&format!("<article id=\"{}\">", route.operation.id)));
        }
        assert!(page.contains("https://a.com/backups"));
        assert!(!page.contains(EXAMPLE_ADDRESS));
        for link in page.split("href=\"").skip(1) {
            let link = link.split('"').next().unwrap();
            if let Some(anchor) = link.strip_prefix('#') {
                assert!(page.contains(&format!("id=\"{anchor}\"")), "{link}");
            } else if let Some(name) = link.strip_prefix("/documentation/") {
                assert!(file(name).is_some(), "{link}");
            }
        }
        assert!(file("script.js").is_some());
        assert!(file("other.js").is_none());
    }

    #[test]
    fn programs_get_the_address_of_the_server() {
        let url = |address: &str| {
            let documentation = Documentation::new(address).unwrap();
            let openapi: Value = serde_json::from_str(documentation.openapi()).unwrap();
            let url = openapi.pointer("/servers/0/url").unwrap().clone();
            (url, documentation.openapi().contains(EXAMPLE_ADDRESS))
        };

        // Even a strange address cannot break the JSON.
        for address in ["https://a.com", "https://a.com\""] {
            assert_eq!(url(address), (address.into(), false));
        }
        assert_eq!(url(""), ("/".into(), true));
    }

    #[test]
    fn programs_get_the_version_and_all_references_work() {
        let documentation = Documentation::new("").unwrap();

        let openapi: Value = serde_json::from_str(documentation.openapi()).unwrap();

        assert_eq!(openapi.pointer("/info/version").unwrap(), VERSION);
        let references = documentation.openapi().split("\"$ref\":\"#").skip(1);
        for reference in references.map(|rest| rest.split('"').next().unwrap()) {
            assert!(openapi.pointer(reference).is_some(), "{reference}");
        }
    }
}
