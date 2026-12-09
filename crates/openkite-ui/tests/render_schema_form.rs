//! SSR render tests for the schema-driven create form: the field tree is actually
//! fillable (list rows, map entries, name/namespace), the int-or-string toggle uses a
//! class the console's frozen CSS defines, and a refusal shows the apiserver's message
//! verbatim without dropping the fields the user already typed.

use dioxus::prelude::*;
use openkite_ui::schema_form::{fields_from_schema, Change, FormState};
use openkite_ui::schema_form_view::SchemaForm;
use serde_json::{json, Value};

fn spec_schema() -> Value {
    json!({
        "type": "object",
        "required": ["size"],
        "properties": {
            "size": {"type": "string", "enum": ["small", "medium", "large"]},
            "replicas": {"type": "integer", "minimum": 1, "maximum": 10}
        }
    })
}

/// A spec with a list of objects, a map of strings and an int-or-string field: the
/// three shapes a create form has to be able to fill.
fn nested_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "rules": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "host": {"type": "string"},
                        "ports": {"type": "array", "items": {"type": "integer"}}
                    }
                }
            },
            "labels": {"type": "object", "additionalProperties": {"type": "string"}},
            "port": {"x-kubernetes-int-or-string": true}
        }
    })
}

fn fields_for(schema: &Value) -> Vec<openkite_ui::schema_form::Field> {
    fields_from_schema(schema, "spec")
}

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    form: FormState,
}

#[component]
fn Harness(props: HarnessProps) -> Element {
    rsx! {
        SchemaForm {
            title: "Widget / new",
            form: props.form.clone(),
            on_change: move |_change: Change| {},
            on_submit: move |_| {},
            on_close: move |_| {},
        }
    }
}

fn render(form: FormState) -> String {
    let mut dom = VirtualDom::new_with_props(Harness, HarnessProps { form });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

/// The opening tag of the Create button, so an assertion about `disabled` cannot be
/// satisfied by some other element on the page.
fn submit_button(html: &str) -> &str {
    let start = html
        .find("data-action=\"submit\"")
        .expect("the Create button is rendered");
    let end = html[start..].find('>').expect("the tag closes") + start;
    &html[start..=end]
}

#[test]
fn the_form_labels_its_fields_and_marks_the_required_one() {
    let html = render(FormState::new(fields_for(&spec_schema())));
    assert!(html.contains("size"), "the field name is rendered");
    assert!(
        html.contains("(required)"),
        "the required marker reads back in the HTML text"
    );
    assert!(html.contains("replicas"), "the optional field also renders");
}

#[test]
fn an_array_field_renders_list_rows_with_add_and_remove_controls() {
    // D5: `.set-list` is a list, so its children must be `ul`/`li`
    // (docs/reference/opendesign-console/openkite-charts.css:1363 — `.set-list` is the
    // `list-style:none` block and `.set-item` its divider at :1364).
    let mut form = FormState::new(fields_for(&nested_schema()));
    form.apply(Change::AddRow("spec.rules".into()));
    form.apply(Change::Set {
        path: "spec.rules[0].host".into(),
        value: json!("example.com"),
    });
    form.set("spec.port", json!("8080"));
    let html = render(form);

    // D5: the rows are real list items, not divs inside a class meant for a list.
    assert!(
        html.contains("<ul class=\"set-list\">"),
        "the rows live in a `ul.set-list`"
    );
    assert!(
        html.contains("<li class=\"set-item\">"),
        "each row is a `li.set-item`, the child `.set-list` is styled for"
    );
    assert!(
        html.contains("data-row=\"0\""),
        "the row carries its position so Remove targets it"
    );
    assert!(
        html.contains("Remove rules 0"),
        "the remove control names the row it drops"
    );
    assert!(
        html.contains("data-add=\"row\""),
        "an Add-row control exists (D1: the form was unfillable without it)"
    );
    assert!(
        html.contains("example.com"),
        "a value already in the row renders inside it"
    );

    // D1: the row's path is a real position, not a literal `rules[0]` key.
    assert!(
        html.contains("id=\"spec.rules[0].host\""),
        "the nested control is addressed by its own path"
    );

    // D4: the int-or-string field is a segmented toggle over an input, using `.seg` —
    // a class the frozen CSS defines at openkite-charts.css:244 (`.seg`), :245
    // (`.seg button`), :246 (`.seg button[aria-pressed="true"]`). `.segmented` has no
    // rule in any of the three sheets, so it must not be used.
    assert!(
        html.contains("class=\"seg\""),
        "the type toggle uses the segmented block the console ships"
    );
    assert!(
        !html.contains("segmented"),
        "`.segmented` is not a class in the frozen CSS"
    );
    assert!(
        html.contains("aria-pressed=\"true\""),
        "the pressed side reads back for assistive tech"
    );
}

#[test]
fn a_map_field_renders_an_editable_entry_and_an_add_control() {
    // D2: entries were read-only spans with no way to add one.
    let mut form = FormState::new(fields_for(&nested_schema()));
    form.apply(Change::AddEntry("spec.labels".into()));
    form.apply(Change::Set {
        path: openkite_ui::schema_form::entry_path("spec.labels", "key"),
        value: json!("value"),
    });
    let html = render(form);

    assert!(
        html.contains("data-add=\"entry\""),
        "an Add-entry control exists"
    );
    // The key itself is an editable input, not static text.
    assert!(
        html.contains("data-map-key=\"key\""),
        "the entry's key is rendered as an editable control"
    );
    let key_at = html
        .find("data-map-key=\"key\"")
        .expect("the entry's key control is rendered");
    assert!(
        html[..key_at].ends_with("<label class=\"field\"><input "),
        "the key editor is a bare input inside a .field label, which is the only shape \
         the stylesheet's `.field input` rule reaches (key at byte {key_at})"
    );
    // The value is an input addressed at the entry's own quoted path, which is what
    // makes the entry editable rather than a read-only span. The quotes inside the path
    // arrive escaped in the attribute, so the assertion names the escaped form.
    assert!(
        html.contains("id=\"spec.labels[&#34;key&#34;]\" value=\"value\""),
        "the entry's value is an editable control at its own path"
    );
    assert!(
        !html.contains("<span class=\"mono\">value</span>"),
        "the value is not a read-only span"
    );
}

#[test]
fn the_name_and_namespace_controls_gate_the_create_button() {
    // D3: the form collected neither, and Create must stay disabled on an empty name.
    let html = render(FormState::new(fields_for(&spec_schema())));
    assert!(html.contains("id=\"meta-name\""), "a Name input exists");
    assert!(
        html.contains("id=\"meta-namespace\""),
        "a Namespace input exists"
    );
    assert!(html.contains("Name (required)"), "Name is visibly required");
    assert!(
        submit_button(&html).contains("disabled"),
        "an empty name keeps Create disabled"
    );

    let mut named = FormState::new(fields_for(&spec_schema()));
    named.apply(Change::Name("my-widget".into()));
    let html = render(named);
    assert!(html.contains("value=\"my-widget\""), "the name is echoed");
    assert!(
        !submit_button(&html).contains("disabled"),
        "a name arms Create"
    );
}

#[test]
fn a_rejected_submit_shows_the_message_and_keeps_the_fields() {
    let mut form = FormState::new(fields_for(&spec_schema()));
    form.set("spec.size", json!("medium"));
    form.apply(Change::Name("my-widget".into()));
    let refusal = form.submit("demo.io/v1", "Widget", |_resource| {
        Err("spec.replicas: Invalid value: 99: must be no more than 10".to_owned())
    });
    assert!(refusal.is_err());

    let html = render(form);
    assert!(html.contains("spec.replicas: Invalid value: 99: must be no more than 10"));
    assert!(html.contains("medium"));
    assert!(html.contains("Retry"));
}

#[test]
fn form_renders_only_field_and_set_classes_not_input() {
    let form = FormState::new(fields_for(&spec_schema()));
    let html = render(form);
    assert!(
        !html.contains("class=\"input\""),
        "bare input class is not used"
    );
    assert!(html.contains("class=\"field"), "fields use the field class");
}

#[test]
fn form_does_not_dangle_label_for_attributes() {
    let mut form = FormState::new(fields_for(&nested_schema()));
    form.apply(Change::AddRow("spec.rules".into()));
    let html = render(form);
    for line in html.lines() {
        if line.contains("for=") {
            let name_match = line.contains("id=");
            assert!(
                name_match,
                "label for='{}' has a corresponding id in the form",
                line
            );
        }
    }
}
