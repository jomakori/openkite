//! Renders a [`FormState`] as a field tree: required fields marked, enums as a select,
//! booleans as a checkbox, numbers with their bounds shown as `min`/`max` on the input,
//! arrays of scalars as repeatable rows, objects/maps nested recursively. Controls reuse
//! the console's existing `input`/`btn`/`seg`/`set-list` vocabulary — `.seg` is the
//! segmented block from `docs/reference/opendesign-console/openkite-charts.css:244` — so
//! nothing here is a new component class.
//!
//! The view holds no state: every control emits a [`Change`] and the owner applies it to
//! the [`FormState`] it already has. A rejected submit never clears the fields:
//! [`SchemaForm`] renders whatever [`FormState::values`] holds and shows `message`
//! verbatim above the fields, exactly as the apiserver sent it.

use dioxus::prelude::*;
use serde_json::Value;

use crate::schema_form::{entry_path, value_at, Change, Field, FieldKind, FormPhase, FormState};

#[derive(Props, Clone, PartialEq)]
pub struct SchemaFormProps {
    pub title: String,
    pub form: FormState,
    /// Every edit the form's controls make, applied by the owner with
    /// [`FormState::apply`]. One callback instead of one per control keeps the view free
    /// of state while still making each control testable.
    pub on_change: EventHandler<Change>,
    /// Fired by Create. The owner runs [`FormState::submit`] with its transport, which is
    /// where a 422 becomes [`FormState::message`]; the form itself never writes.
    pub on_submit: EventHandler<()>,
    pub on_close: EventHandler<()>,
}

fn text_at(values: &Value, path: &str) -> String {
    match value_at(values, path) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn bool_at(values: &Value, path: &str) -> bool {
    value_at(values, path)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// One field's label row: name plus, when required, a visible `(required)` marker that
/// reads back under OCR without any new CSS class.
fn label(field: &Field, path: &str) -> Element {
    rsx! {
        label { class: "mono muted", r#for: "{path}",
            "{field.name}"
            if field.required {
                " (required)"
            }
        }
    }
}

fn bounds_hint(minimum: Option<f64>, maximum: Option<f64>) -> Option<String> {
    match (minimum, maximum) {
        (Some(min), Some(max)) => Some(format!("{min}–{max}")),
        (Some(min), None) => Some(format!("≥ {min}")),
        (None, Some(max)) => Some(format!("≤ {max}")),
        (None, None) => None,
    }
}

/// Whether an int-or-string field currently holds a number, which is what decides which
/// side of the toggle reads as pressed.
fn holds_number(values: &Value, path: &str) -> bool {
    matches!(value_at(values, path), Some(Value::Number(_)))
}

/// The control for one field, addressed by its own path. The path is passed in rather
/// than read from [`Field::path`] so the same kind renders correctly inside an array row
/// or a map entry, where the position is part of the address.
fn control(
    kind: &FieldKind,
    name: &str,
    path: &str,
    values: &Value,
    on_change: EventHandler<Change>,
) -> Element {
    match kind {
        FieldKind::String => {
            let current = text_at(values, path);
            rsx! {
                input {
                    class: "input",
                    id: "{path}",
                    value: "{current}",
                    oninput: {
                        let path = path.to_owned();
                        move |event| on_change.call(Change::Set {
                            path: path.clone(),
                            value: Value::String(event.value()),
                        })
                    },
                }
            }
        }
        FieldKind::Enum(options) => {
            let current = text_at(values, path);
            rsx! {
                select {
                    class: "input",
                    id: "{path}",
                    value: "{current}",
                    onchange: {
                        let path = path.to_owned();
                        move |event| on_change.call(Change::Set {
                            path: path.clone(),
                            value: Value::String(event.value()),
                        })
                    },
                    option { value: "", "" }
                    for option_value in options {
                        option { value: "{option_value}", "{option_value}" }
                    }
                }
            }
        }
        FieldKind::Boolean => {
            let current = bool_at(values, path);
            rsx! {
                input {
                    r#type: "checkbox",
                    id: "{path}",
                    checked: current,
                    onchange: {
                        let path = path.to_owned();
                        move |event| on_change.call(Change::Set {
                            path: path.clone(),
                            value: Value::Bool(event.checked()),
                        })
                    },
                }
            }
        }
        FieldKind::Integer { minimum, maximum } | FieldKind::Number { minimum, maximum } => {
            let current = text_at(values, path);
            let hint = bounds_hint(*minimum, *maximum);
            rsx! {
                input {
                    class: "input mono",
                    r#type: "number",
                    id: "{path}",
                    value: "{current}",
                    min: minimum.map(|value| value.to_string()),
                    max: maximum.map(|value| value.to_string()),
                    oninput: {
                        let path = path.to_owned();
                        move |event| {
                            let text = event.value();
                            let parsed = text.parse::<f64>().ok().and_then(serde_json::Number::from_f64);
                            let value = parsed.map_or(Value::String(text), Value::Number);
                            on_change.call(Change::Set { path: path.clone(), value });
                        }
                    },
                }
                if let Some(hint) = hint {
                    span { class: "muted", "{hint}" }
                }
            }
        }
        FieldKind::IntOrString => {
            // `.seg` is the segmented block the console already ships; the pressed side
            // is decided by the JSON type the field actually holds, so the control can
            // never claim a type the resource would not carry.
            let numeric = holds_number(values, path);
            let current = text_at(values, path);
            rsx! {
                div { class: "set-row", "data-field": "int-or-string",
                    div { class: "seg", role: "group", "aria-label": "{name} type",
                        button {
                            r#type: "button",
                            "data-type": "int",
                            "aria-pressed": if numeric { "true" } else { "false" },
                            onclick: {
                                let path = path.to_owned();
                                move |_| {
                                    if !numeric {
                                        on_change.call(Change::ToggleType(path.clone()));
                                    }
                                }
                            },
                            "int"
                        }
                        button {
                            r#type: "button",
                            "data-type": "string",
                            "aria-pressed": if numeric { "false" } else { "true" },
                            onclick: {
                                let path = path.to_owned();
                                move |_| {
                                    if numeric {
                                        on_change.call(Change::ToggleType(path.clone()));
                                    }
                                }
                            },
                            "string"
                        }
                    }
                    input {
                        class: "input mono",
                        id: "{path}",
                        value: "{current}",
                        oninput: {
                            let path = path.to_owned();
                            move |event| {
                                let text = event.value();
                                let value = if numeric {
                                    text.parse::<f64>()
                                        .ok()
                                        .and_then(serde_json::Number::from_f64)
                                        .map_or(Value::String(text), Value::Number)
                                } else {
                                    Value::String(text)
                                };
                                on_change.call(Change::Set { path: path.clone(), value });
                            }
                        },
                    }
                }
            }
        }
        FieldKind::Raw => {
            let current = value_at(values, path)
                .map(|value| serde_yaml_ng::to_string(value).unwrap_or_default())
                .unwrap_or_default();
            rsx! {
                textarea {
                    class: "input mono",
                    id: "{path}",
                    value: "{current}",
                    oninput: {
                        let path = path.to_owned();
                        move |event| {
                            let parsed = serde_yaml_ng::from_str::<Value>(&event.value())
                                .unwrap_or(Value::Null);
                            on_change.call(Change::Set { path: path.clone(), value: parsed });
                        }
                    },
                }
            }
        }
        FieldKind::Array(item) => {
            // The rows come from the values, not from a counter, so a form opened for an
            // existing object shows its rows and a new one starts empty with an Add.
            let count = value_at(values, path)
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let rows: Vec<usize> = (0..count).collect();
            rsx! {
                div { class: "set-group", "data-field": "array",
                    ul { class: "set-list",
                        for index in rows {
                            li { class: "set-item", key: "{index}",
                                {row_control(item, name, path, index, values, on_change)}
                                button {
                                    r#type: "button",
                                    class: "btn icon-btn",
                                    "data-row": "{index}",
                                    aria_label: "Remove {name} {index}",
                                    onclick: {
                                        let path = path.to_owned();
                                        move |_| on_change.call(Change::RemoveRow {
                                            path: path.clone(),
                                            index,
                                        })
                                    },
                                    "×"
                                }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "btn",
                        "data-add": "row",
                        onclick: {
                            let path = path.to_owned();
                            move |_| on_change.call(Change::AddRow(path.clone()))
                        },
                        "+ Add row"
                    }
                }
            }
        }
        FieldKind::Object(nested) => {
            rsx! {
                div { class: "set-group", "data-field": "object",
                    {fields_view(nested, path, values, on_change)}
                }
            }
        }
        FieldKind::Map(value_kind) => {
            let keys: Vec<String> = value_at(values, path)
                .and_then(Value::as_object)
                .map(|entries| entries.keys().cloned().collect())
                .unwrap_or_default();
            rsx! {
                div { class: "set-group", "data-field": "map",
                    ul { class: "set-list",
                        for key in keys {
                            li { class: "set-item", key: "{key}",
                                input {
                                    class: "input mono",
                                    "data-map-key": "{key}",
                                    value: "{key}",
                                    onchange: {
                                        let path = path.to_owned();
                                        let from = key.clone();
                                        move |event| on_change.call(Change::RenameEntry {
                                            path: path.clone(),
                                            from: from.clone(),
                                            to: event.value(),
                                        })
                                    },
                                }
                                {control(
                                    value_kind,
                                    &key,
                                    &entry_path(path, &key),
                                    values,
                                    on_change,
                                )}
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "btn",
                        "data-add": "entry",
                        onclick: {
                            let path = path.to_owned();
                            move |_| on_change.call(Change::AddEntry(path.clone()))
                        },
                        "+ Add entry"
                    }
                }
            }
        }
    }
}

/// One array row: an object row renders its own fields, everything else is a single
/// control at `path[index]`.
fn row_control(
    item: &FieldKind,
    name: &str,
    path: &str,
    index: usize,
    values: &Value,
    on_change: EventHandler<Change>,
) -> Element {
    let row_path = format!("{path}[{index}]");
    match item {
        FieldKind::Object(nested) => rsx! {
            {fields_view(nested, &row_path, values, on_change)}
        },
        other => rsx! {
            {control(other, name, &row_path, values, on_change)}
        },
    }
}

/// The field tree. `base` is the path of the object the fields hang off: empty at the
/// schema root, where each field already carries its own absolute path.
fn fields_view(
    fields: &[Field],
    base: &str,
    values: &Value,
    on_change: EventHandler<Change>,
) -> Element {
    rsx! {
        for field in fields {
            {
                let path = if base.is_empty() {
                    field.path.clone()
                } else {
                    format!("{base}.{}", field.name)
                };
                rsx! {
                    div { class: "set-row", key: "{path}",
                        {label(field, &path)}
                        {control(&field.kind, &field.name, &path, values, on_change)}
                        if let Some(description) = &field.description {
                            span { class: "muted", "{description}" }
                        }
                    }
                }
            }
        }
    }
}

/// `metadata.name` and `metadata.namespace`, which the apiserver requires before the
/// spec is even looked at: the mockup's create dialog collects exactly these two.
fn identity_view(form: &FormState, on_change: EventHandler<Change>) -> Element {
    let namespace = form.namespace.clone().unwrap_or_default();
    rsx! {
        div { class: "set-group", "data-field": "identity",
            div { class: "set-row",
                label { class: "mono muted", r#for: "meta-name", "Name (required)" }
                input {
                    class: "input mono",
                    id: "meta-name",
                    value: "{form.name}",
                    oninput: move |event| on_change.call(Change::Name(event.value())),
                }
            }
            div { class: "set-row",
                label { class: "mono muted", r#for: "meta-namespace", "Namespace" }
                input {
                    class: "input mono",
                    id: "meta-namespace",
                    value: "{namespace}",
                    placeholder: "default",
                    oninput: move |event| on_change.call(Change::Namespace(event.value())),
                }
            }
        }
    }
}

#[component]
pub fn SchemaForm(props: SchemaFormProps) -> Element {
    let form = props.form.clone();
    let pending = form.phase == FormPhase::Pending;
    let rejected = form.phase == FormPhase::Rejected;
    let ready = form.can_submit();

    rsx! {
        section { class: "yaml-editor", "data-surface": "schema-form",
            header { class: "inspector-header",
                h2 { class: "insp-title", "New resource" }
                span { class: "mono muted", "{props.title}" }
                button {
                    r#type: "button",
                    class: "icon-btn",
                    aria_label: "Close form",
                    onclick: move |_| props.on_close.call(()),
                    "×"
                }
            }
            if let Some(message) = &form.message {
                div { class: "yaml-status bad", role: "alert", "{message}" }
            }
            {identity_view(&form, props.on_change)}
            {fields_view(&form.fields, "", &form.values, props.on_change)}
            div { class: "yaml-btns",
                button {
                    r#type: "button",
                    class: "btn btn-primary",
                    "data-action": "submit",
                    disabled: !ready,
                    onclick: move |_| props.on_submit.call(()),
                    if pending { "Submitting…" } else if rejected { "Retry" } else { "Create" }
                }
            }
        }
    }
}
