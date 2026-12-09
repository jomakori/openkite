//! Pure model that turns a CRD's `openAPIV3Schema` into a field tree a form can
//! render, and turns the filled-in values back into a resource. Nothing here talks to
//! a cluster: [`schema_from_crd`] takes the CRD object the console already fetched, and
//! [`FormState`] tracks what the user typed plus whatever the apiserver said about it,
//! so every branch is reachable from a test.

use serde_json::{Map, Value};

/// How one property resolves into a control.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    String,
    /// `type: string` with an `enum:` turns into a select.
    Enum(Vec<String>),
    Boolean,
    Number {
        minimum: Option<f64>,
        maximum: Option<f64>,
    },
    Integer {
        minimum: Option<f64>,
        maximum: Option<f64>,
    },
    /// Scalars repeated as rows; carries the element kind.
    Array(Box<FieldKind>),
    /// A nested mapping with its own properties, rendered as a structured widget.
    Object(Vec<Field>),
    /// `additionalProperties`: free-form key/value rows of one value kind.
    Map(Box<FieldKind>),
    /// `x-kubernetes-preserve-unknown-fields`: unwalkable, shown as a raw YAML block.
    Raw,
    /// `x-kubernetes-int-or-string`: a text field plus a type toggle.
    IntOrString,
}

/// One field in the generated tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    /// Absolute path from the schema root, e.g. `spec.replicas`. Inside an array a row
    /// carries its position (`spec.rules[0].host`) and a map entry carries a quoted key
    /// (`spec.labels["team"]`); [`FormState::set`] parses both, so neither becomes a
    /// literal key named `rules[0]`.
    pub path: String,
    pub required: bool,
    pub kind: FieldKind,
    pub description: Option<String>,
}

/// Picks the schema to render from a `CustomResourceDefinition` object: the storage
/// version among the served ones, falling back to the first served version. `None`
/// when nothing is served or the kind carries no CRD at all (a built-in).
pub fn schema_from_crd(crd: &Value) -> Option<Value> {
    let versions = crd.get("spec")?.get("versions")?.as_array()?;
    let served: Vec<&Value> = versions
        .iter()
        .filter(|version| version.get("served").and_then(Value::as_bool) == Some(true))
        .collect();
    let chosen = served
        .iter()
        .find(|version| version.get("storage").and_then(Value::as_bool) == Some(true))
        .or_else(|| served.first())?;
    chosen.get("schema")?.get("openAPIV3Schema").cloned()
}

/// Which create surface the console should open for a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The schema-driven form: the kind is backed by a CRD that describes properties.
    Form,
    /// The plain YAML editor: a built-in, or a CRD whose schema says nothing to render.
    Editor,
}

/// Decides the create surface from the CRD schema the console already fetched: a schema
/// with at least one property gets the form, anything else keeps the YAML editor. Called
/// before there is a field tree, so the decision is one function rather than a caller
/// inspecting an empty [`fields_from_schema`] result.
pub fn creation_surface(schema: Option<&Value>) -> Surface {
    let has_properties = schema
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .is_some_and(|properties| !properties.is_empty());
    if has_properties {
        Surface::Form
    } else {
        Surface::Editor
    }
}

/// Walks `properties`/`required` into a field tree. `path` is the dotted prefix already
/// consumed; pass `""` for the schema root.
pub fn fields_from_schema(schema: &Value, path: &str) -> Vec<Field> {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let mut fields: Vec<Field> = properties
        .iter()
        .map(|(name, prop)| {
            let child_path = child_path(path, name);
            Field {
                name: name.clone(),
                path: child_path.clone(),
                required: required.contains(&name.as_str()),
                kind: kind_from_schema(prop, &child_path),
                description: prop
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }
        })
        .collect();
    fields.sort_by(|left, right| left.name.cmp(&right.name));
    fields
}

fn child_path(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_owned()
    } else {
        format!("{path}.{name}")
    }
}

fn kind_from_schema(prop: &Value, path: &str) -> FieldKind {
    if prop
        .get("x-kubernetes-preserve-unknown-fields")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return FieldKind::Raw;
    }
    if prop
        .get("x-kubernetes-int-or-string")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return FieldKind::IntOrString;
    }

    match prop.get("type").and_then(Value::as_str) {
        Some("string") => match prop.get("enum").and_then(Value::as_array) {
            Some(options) => FieldKind::Enum(
                options
                    .iter()
                    .filter_map(|value| value.as_str().map(str::to_owned))
                    .collect(),
            ),
            None => FieldKind::String,
        },
        Some("boolean") => FieldKind::Boolean,
        Some("integer") => {
            let (minimum, maximum) = bounds(prop);
            FieldKind::Integer { minimum, maximum }
        }
        Some("number") => {
            let (minimum, maximum) = bounds(prop);
            FieldKind::Number { minimum, maximum }
        }
        Some("array") => {
            let item = prop
                .get("items")
                .map(|items| kind_from_schema(items, path))
                .unwrap_or(FieldKind::String);
            FieldKind::Array(Box::new(item))
        }
        Some("object") => object_kind(prop, path),
        // A schema with no `type` but its own `properties` is still an object (common
        // at the CRD root, which never repeats `type: object` on every level).
        None if prop.get("properties").is_some() => object_kind(prop, path),
        _ => FieldKind::String,
    }
}

fn bounds(prop: &Value) -> (Option<f64>, Option<f64>) {
    (
        prop.get("minimum").and_then(Value::as_f64),
        prop.get("maximum").and_then(Value::as_f64),
    )
}

/// Parses typed text into a JSON number the way a schema-typed numeric control should:
/// an integer token (`"3"`, `"8080"`) always becomes an `i64` so it round-trips as `3`,
/// never `3.0`. A fractional token only parses when `allow_decimal` is set, which is
/// true for a `number`-typed field and false for `integer` and the int-or-string
/// toggle — `x-kubernetes-int-or-string` allows only a JSON string or a JSON integer,
/// never a float.
pub fn parse_number(text: &str, allow_decimal: bool) -> Option<serde_json::Number> {
    if let Ok(integer) = text.parse::<i64>() {
        return Some(integer.into());
    }
    if allow_decimal {
        if let Ok(decimal) = text.parse::<f64>() {
            return serde_json::Number::from_f64(decimal);
        }
    }
    None
}

fn object_kind(prop: &Value, path: &str) -> FieldKind {
    if prop.get("properties").is_some() {
        return FieldKind::Object(fields_from_schema(prop, path));
    }
    match prop.get("additionalProperties") {
        Some(additional) if additional.is_object() => {
            FieldKind::Map(Box::new(kind_from_schema(additional, path)))
        }
        Some(Value::Bool(true)) | None => FieldKind::Raw,
        _ => FieldKind::Map(Box::new(FieldKind::String)),
    }
}

/// Where the form is in the submit/apiserver cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormPhase {
    #[default]
    Editing,
    Pending,
    Applied,
    /// The apiserver refused the write; the contents and its message are held.
    Rejected,
}

/// The transport's verdict on one submit: `Ok(())` when the apiserver took the write,
/// `Err(message)` carrying the apiserver's own text when it refused it.
pub type SubmitOutcome = Result<(), String>;

/// One edit the form asks its owner to make. The view emits these and
/// [`FormState::apply`] is the only place they turn into state, so every control is
/// reachable from a test without a running component.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A value typed into a control, addressed by its field path.
    Set { path: String, value: Value },
    /// `metadata.name`.
    Name(String),
    /// `metadata.namespace`; blank means the kind is cluster-scoped.
    Namespace(String),
    /// Append one row to the array at the path.
    AddRow(String),
    /// Drop one row from the array at the path.
    RemoveRow { path: String, index: usize },
    /// Append one entry to the map at the path.
    AddEntry(String),
    /// Rename one map entry, keeping its value.
    RenameEntry {
        path: String,
        from: String,
        to: String,
    },
    /// Flip an int-or-string field between a JSON string and a JSON number.
    ToggleType(String),
}

/// The form's live values and the outcome of the last submit. Validation here is
/// advisory only — the apiserver is the authority, so a rejection never clears
/// `values`, it only attaches the message.
#[derive(Clone, Debug, PartialEq)]
pub struct FormState {
    pub fields: Vec<Field>,
    /// The values the user has entered, as a JSON object. Keys are only ever present
    /// when something set them, so an absent optional field stays absent rather than
    /// becoming a `null`.
    pub values: Value,
    /// `metadata.name`. Required: Create stays disabled while it is blank.
    pub name: String,
    /// `metadata.namespace`; `None` for a cluster-scoped kind.
    pub namespace: Option<String>,
    pub phase: FormPhase,
    /// The apiserver's rejection message, verbatim, when `phase` is `Rejected`.
    pub message: Option<String>,
}

impl FormState {
    /// Opens a blank form for the given field tree.
    pub fn new(fields: Vec<Field>) -> Self {
        FormState {
            fields,
            values: Value::Object(Map::new()),
            name: String::new(),
            namespace: None,
            phase: FormPhase::Editing,
            message: None,
        }
    }

    /// Applies one edit from the view. Every control goes through here, which is why a
    /// test can drive the whole form without a rendered component.
    pub fn apply(&mut self, change: Change) {
        match change {
            Change::Set { path, value } => self.set(&path, value),
            Change::Name(name) => self.set_name(name),
            Change::Namespace(namespace) => self.set_namespace(&namespace),
            Change::AddRow(path) => self.push_row(&path),
            Change::RemoveRow { path, index } => self.remove_row(&path, index),
            Change::AddEntry(path) => {
                self.add_entry(&path);
            }
            Change::RenameEntry { path, from, to } => {
                self.rename_entry(&path, &from, &to);
            }
            Change::ToggleType(path) => {
                self.toggle_int_or_string(&path);
            }
        }
    }

    /// Sets one field's value by its path, creating intermediate objects and array
    /// positions as needed. Editing after a rejection clears the message, since the form
    /// moved on.
    pub fn set(&mut self, path: &str, value: Value) {
        set_path(&mut self.values, path, value);
        self.touch();
    }

    /// Records the name the user typed. `values` is untouched: the name belongs to
    /// `metadata`, which [`Self::to_resource`] builds.
    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
        self.touch();
    }

    /// Records the namespace; blank means the kind is cluster-scoped.
    pub fn set_namespace(&mut self, namespace: &str) {
        let namespace = namespace.trim();
        self.namespace = if namespace.is_empty() {
            None
        } else {
            Some(namespace.to_owned())
        };
        self.touch();
    }

    /// Whether Create is armed: a name is required, and no write is in flight.
    pub fn can_submit(&self) -> bool {
        !self.name.trim().is_empty() && self.phase != FormPhase::Pending
    }

    /// Appends one row to the array at the path, so the control has something to edit.
    /// A row of objects starts as an empty object, so a field the user never touches
    /// never serialises the row as `null`; any other item kind starts absent, since
    /// only the keys/positions the user actually types should appear.
    pub fn push_row(&mut self, path: &str) {
        let rows = value_at(&self.values, path)
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let item_is_object = matches!(
            find_field_kind(&self.fields, &schema_path(path)),
            Some(FieldKind::Array(item)) if matches!(item.as_ref(), FieldKind::Object(_))
        );
        let row = if item_is_object {
            Value::Object(Map::new())
        } else {
            Value::Null
        };
        set_path(&mut self.values, &format!("{path}[{rows}]"), row);
        self.touch();
    }

    /// Drops one row from the array at the path. An array the user empties is removed
    /// with the row, so it never serialises as `[]`, and its parent is pruned when that
    /// ends up empty too.
    pub fn remove_row(&mut self, path: &str, index: usize) {
        let segments = parse_path(path);
        let emptied = match value_at_mut(&mut self.values, &segments) {
            Some(Value::Array(rows)) => {
                if index < rows.len() {
                    rows.remove(index);
                }
                rows.is_empty()
            }
            _ => return,
        };
        if emptied {
            remove_at(&mut self.values, &segments);
        }
        self.touch();
    }

    /// Appends an entry to the map at the path, returning the key it chose (`key`, then
    /// `key2`, …) so a new row never overwrites an existing entry.
    pub fn add_entry(&mut self, path: &str) -> String {
        let taken = value_at(&self.values, path)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut suffix = 1usize;
        let key = loop {
            let candidate = if suffix == 1 {
                "key".to_owned()
            } else {
                format!("key{suffix}")
            };
            if !taken.contains_key(&candidate) {
                break candidate;
            }
            suffix += 1;
        };
        set_path(
            &mut self.values,
            &entry_path(path, &key),
            Value::String(String::new()),
        );
        self.touch();
        key
    }

    /// Re-inserts a map entry under a new literal key, keeping its value.
    pub fn rename_entry(&mut self, path: &str, from: &str, to: &str) -> bool {
        if from == to {
            return true;
        }
        if to.trim().is_empty()
            || object_at(&self.values, path).is_some_and(|object| object.contains_key(to))
        {
            return false;
        }
        let Some(object) = object_at_mut(&mut self.values, path) else {
            return false;
        };
        let Some(value) = object.remove(from) else {
            return false;
        };
        object.insert(to.to_owned(), value);
        self.touch();
        true
    }

    /// Flips an int-or-string field between a JSON string and a JSON number: the two
    /// shapes `x-kubernetes-int-or-string` allows. Text that cannot parse as a number
    /// stays a string, since a number cannot hold it.
    pub fn toggle_int_or_string(&mut self, path: &str) -> bool {
        match value_at(&self.values, path).cloned() {
            Some(Value::Number(number)) => {
                self.set(path, Value::String(number.to_string()));
                true
            }
            Some(Value::String(text)) => match text.parse::<i64>() {
                Ok(number) => {
                    self.set(path, Value::Number(number.into()));
                    true
                }
                Err(_) => false,
            },
            _ => false,
        }
    }

    /// Runs one submit through the transport: marks pending, hands the built resource to
    /// `send`, then records the verdict. A refusal keeps `values` exactly as the user
    /// typed them and holds the apiserver's message verbatim; the `Err` comes back so the
    /// caller can log it too.
    pub fn submit<F>(&mut self, api_version: &str, kind: &str, send: F) -> SubmitOutcome
    where
        F: FnOnce(&Value) -> SubmitOutcome,
    {
        let resource = self.to_resource(api_version, kind, &self.name, self.namespace.as_deref());
        self.pending();
        match send(&resource) {
            Ok(()) => {
                self.applied();
                Ok(())
            }
            Err(message) => {
                self.rejected(message.clone());
                Err(message)
            }
        }
    }

    /// Editing after a rejection clears the message, since the form moved on. A write in
    /// flight keeps its phase: the user cannot retype their way out of `Pending`.
    fn touch(&mut self) {
        if self.phase == FormPhase::Pending {
            return;
        }
        self.phase = FormPhase::Editing;
        self.message = None;
    }

    /// Marks the request in flight.
    pub fn pending(&mut self) {
        self.phase = FormPhase::Pending;
    }

    /// Records a successful write.
    pub fn applied(&mut self) {
        self.phase = FormPhase::Applied;
        self.message = None;
    }

    /// Records a refusal. `values` is untouched: the contents stay exactly what the
    /// user had, and the message is kept verbatim for display.
    pub fn rejected(&mut self, message: impl Into<String>) {
        self.phase = FormPhase::Rejected;
        self.message = Some(message.into());
    }

    /// The resource this form would submit: the values the user set, merged under
    /// `apiVersion`/`kind`/`metadata.name` (and `metadata.namespace` when given).
    pub fn to_resource(
        &self,
        api_version: &str,
        kind: &str,
        name: &str,
        namespace: Option<&str>,
    ) -> Value {
        let mut object = self.values.as_object().cloned().unwrap_or_default();
        object.insert(
            "apiVersion".to_owned(),
            Value::String(api_version.to_owned()),
        );
        object.insert("kind".to_owned(), Value::String(kind.to_owned()));
        let mut metadata = object
            .remove("metadata")
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        metadata.insert("name".to_owned(), Value::String(name.to_owned()));
        if let Some(namespace) = namespace {
            metadata.insert("namespace".to_owned(), Value::String(namespace.to_owned()));
        }
        object.insert("metadata".to_owned(), Value::Object(metadata));
        Value::Object(object)
    }
}

/// One step of a field path: an object key, or an array position written `[n]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Segment<'a> {
    Key(&'a str),
    Index(usize),
}

/// The path of one map entry. The key is quoted so a key that itself contains dots —
/// `kubernetes.io/name` — still addresses one entry, not a chain of objects.
pub fn entry_path(path: &str, key: &str) -> String {
    format!("{path}[\"{key}\"]")
}

/// The schema path behind a value path. A row index or a map key addresses a value, not
/// a place in the field tree, so those segments are dropped.
fn schema_path(path: &str) -> Vec<Segment<'_>> {
    parse_path(path)
        .into_iter()
        .filter(|segment| matches!(segment, Segment::Key(_)))
        .collect()
}

/// The kind the schema declares at a path. Fields carry absolute paths while the tree may
/// be rooted below the schema root (the form is built from `spec` down), so the match is by
/// normalised path with row indices removed, not by walking names from the root.
fn find_field_kind<'a>(fields: &'a [Field], segments: &[Segment<'_>]) -> Option<&'a FieldKind> {
    let wanted: Vec<&str> = segments
        .iter()
        .filter_map(|segment| match segment {
            Segment::Key(key) => Some(*key),
            Segment::Index(_) => None,
        })
        .collect();
    fn normalised(path: &str) -> String {
        let mut out = String::with_capacity(path.len());
        let mut depth = 0usize;
        for character in path.chars() {
            match character {
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                _ if depth == 0 => out.push(character),
                _ => {}
            }
        }
        out
    }
    fn walk<'a>(fields: &'a [Field], wanted: &str) -> Option<&'a FieldKind> {
        for field in fields {
            let path = normalised(&field.path);
            if path == wanted || path.ends_with(&format!(".{wanted}")) {
                return Some(&field.kind);
            }
            let nested = match &field.kind {
                FieldKind::Object(children) => Some(children.as_slice()),
                FieldKind::Array(item) => match item.as_ref() {
                    FieldKind::Object(children) => Some(children.as_slice()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(children) = nested {
                if let Some(kind) = walk(children, wanted) {
                    return Some(kind);
                }
            }
        }
        None
    }
    walk(fields, &wanted.join("."))
}

/// Splits a field path into keys and array positions, so `spec.rules[0].ports[1]`
/// addresses the second port of the first rule instead of a key named `rules[0]`.
/// Dots inside a quoted key (`spec.labels["app.kubernetes.io/name"]`) do not split:
/// the scan tracks quoting, so a key that contains dots stays one segment.
fn parse_path(path: &str) -> Vec<Segment<'_>> {
    let mut segments = Vec::new();
    let mut start = 0usize;
    let mut quoted = false;
    for (index, byte) in path.bytes().enumerate() {
        match byte {
            b'"' => quoted = !quoted,
            b'.' if !quoted => {
                push_step(&mut segments, &path[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < path.len() {
        push_step(&mut segments, &path[start..]);
    }
    segments
}

/// One step of a path: `key`, or `key[n]`, or `key["quoted key"]`.
fn push_step<'a>(segments: &mut Vec<Segment<'a>>, step: &'a str) {
    let (key, mut rest) = match step.find('[') {
        Some(bracket) => (&step[..bracket], &step[bracket..]),
        None => (step, ""),
    };
    if !key.is_empty() {
        segments.push(Segment::Key(key));
    }
    while let Some(bracket) = rest.find('[') {
        let tail = &rest[bracket + 1..];
        if let Some(quoted) = tail.strip_prefix('"') {
            let Some(close) = quoted.find('"') else { break };
            segments.push(Segment::Key(&quoted[..close]));
            rest = quoted[close + 1..]
                .strip_prefix(']')
                .unwrap_or(&quoted[close + 1..]);
            continue;
        }
        let Some(close) = tail.find(']') else { break };
        if let Ok(index) = tail[..close].parse::<usize>() {
            segments.push(Segment::Index(index));
        }
        rest = &tail[close + 1..];
    }
}

/// Reads the value at a field path, `None` when the user never set it. Array positions
/// are written `[n]` and map keys are quoted (`spec.labels["team"]`).
pub fn value_at<'a>(values: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cursor = values;
    for segment in parse_path(path) {
        cursor = match segment {
            Segment::Key(key) => cursor.get(key)?,
            Segment::Index(index) => cursor.get(index)?,
        };
    }
    Some(cursor)
}

fn value_at_mut<'a>(values: &'a mut Value, segments: &[Segment<'_>]) -> Option<&'a mut Value> {
    let mut cursor = values;
    for segment in segments {
        cursor = match segment {
            Segment::Key(key) => cursor.as_object_mut()?.get_mut(*key)?,
            Segment::Index(index) => cursor.as_array_mut()?.get_mut(*index)?,
        };
    }
    Some(cursor)
}

/// The object at a path, created when the user has not touched the map yet.
/// The mapping at a path, for reads: used to refuse a rename before the source key is
/// removed, so a rejected rename cannot leave the object half-edited.
fn object_at<'a>(values: &'a Value, path: &str) -> Option<&'a Map<String, Value>> {
    value_at(values, path).and_then(Value::as_object)
}

fn object_at_mut<'a>(values: &'a mut Value, path: &str) -> Option<&'a mut Map<String, Value>> {
    let cursor = value_at_mut(values, &parse_path(path))?;
    if !cursor.is_object() {
        *cursor = Value::Object(Map::new());
    }
    cursor.as_object_mut()
}

/// Sets a value at a field path, creating intermediate objects and array positions on
/// demand and never touching a sibling, so a field the user did not fill stays absent.
fn set_path(root: &mut Value, path: &str, value: Value) {
    let segments = parse_path(path);
    if segments.is_empty() {
        *root = value;
        return;
    }
    set_segments(root, &segments, value);
}

fn set_segments(cursor: &mut Value, segments: &[Segment<'_>], value: Value) {
    let Some((head, rest)) = segments.split_first() else {
        *cursor = value;
        return;
    };
    match head {
        Segment::Key(key) => {
            if !cursor.is_object() {
                *cursor = Value::Object(Map::new());
            }
            let object = cursor.as_object_mut().expect("an object was just ensured");
            if rest.is_empty() {
                object.insert((*key).to_owned(), value);
                return;
            }
            let child = object.entry((*key).to_owned()).or_insert(Value::Null);
            set_segments(child, rest, value);
        }
        Segment::Index(index) => {
            if !cursor.is_array() {
                *cursor = Value::Array(Vec::new());
            }
            let array = cursor.as_array_mut().expect("an array was just ensured");
            while array.len() <= *index {
                array.push(Value::Null);
            }
            if rest.is_empty() {
                array[*index] = value;
                return;
            }
            set_segments(&mut array[*index], rest, value);
        }
    }
}

/// Removes the node at `segments` and then every container the removal leaves empty, so
/// an array the user emptied disappears instead of serialising as `[]`. Returns whether
/// the container it was handed is now empty.
fn remove_at(cursor: &mut Value, segments: &[Segment<'_>]) -> bool {
    let Some((head, rest)) = segments.split_first() else {
        return false;
    };
    match head {
        Segment::Key(key) => {
            let Some(object) = cursor.as_object_mut() else {
                return false;
            };
            if rest.is_empty() {
                object.remove(*key);
            } else {
                let emptied = object
                    .get_mut(*key)
                    .is_some_and(|child| remove_at(child, rest));
                if emptied {
                    object.remove(*key);
                }
            }
            object.is_empty()
        }
        Segment::Index(index) => {
            let Some(array) = cursor.as_array_mut() else {
                return false;
            };
            if rest.is_empty() {
                if *index < array.len() {
                    array.remove(*index);
                }
            } else {
                let emptied = array
                    .get_mut(*index)
                    .is_some_and(|child| remove_at(child, rest));
                if emptied {
                    array.remove(*index);
                }
            }
            array.is_empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A scalars-only schema: one required string, one enum, one bounded integer, one
    /// optional boolean.
    fn scalar_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "spec": {
                    "type": "object",
                    "required": ["size"],
                    "properties": {
                        "size": {"type": "string", "enum": ["small", "medium", "large"]},
                        "replicas": {"type": "integer", "minimum": 1, "maximum": 10},
                        "paused": {"type": "boolean"}
                    }
                }
            }
        })
    }

    /// A schema with lists and maps nested two levels deep, plus the two crash-prone
    /// extensions.
    fn nested_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "spec": {
                    "type": "object",
                    "required": ["rules"],
                    "properties": {
                        "rules": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "required": ["host"],
                                "properties": {
                                    "host": {"type": "string"},
                                    "ports": {
                                        "type": "array",
                                        "items": {"type": "integer"}
                                    }
                                }
                            }
                        },
                        "labels": {
                            "type": "object",
                            "additionalProperties": {"type": "string"}
                        },
                        "raw": {
                            "type": "object",
                            "x-kubernetes-preserve-unknown-fields": true
                        },
                        "port": {
                            "x-kubernetes-int-or-string": true
                        }
                    }
                }
            }
        })
    }

    #[test]
    fn scalar_fixture_reports_required_enum_and_bounds() {
        let schema = scalar_schema();
        let spec_prop = schema.get("properties").unwrap().get("spec").unwrap();
        let fields = fields_from_schema(spec_prop, "spec");

        let size = fields.iter().find(|field| field.name == "size").unwrap();
        assert!(size.required, "`size` is in `required`");
        assert_eq!(size.path, "spec.size");
        assert_eq!(
            size.kind,
            FieldKind::Enum(vec!["small".into(), "medium".into(), "large".into()])
        );

        let replicas = fields
            .iter()
            .find(|field| field.name == "replicas")
            .unwrap();
        assert!(!replicas.required);
        assert_eq!(
            replicas.kind,
            FieldKind::Integer {
                minimum: Some(1.0),
                maximum: Some(10.0)
            }
        );

        let paused = fields.iter().find(|field| field.name == "paused").unwrap();
        assert!(!paused.required);
        assert_eq!(paused.kind, FieldKind::Boolean);
    }

    #[test]
    fn nested_fixture_walks_two_levels_without_crashing() {
        let schema = nested_schema();
        let spec_prop = schema.get("properties").unwrap().get("spec").unwrap();
        let fields = fields_from_schema(spec_prop, "spec");

        let rules = fields.iter().find(|field| field.name == "rules").unwrap();
        assert!(rules.required, "`rules` is in `required`");
        let FieldKind::Array(item) = &rules.kind else {
            panic!("rules must be an array, got {:?}", rules.kind);
        };
        let FieldKind::Object(row_fields) = item.as_ref() else {
            panic!("array items must be an object, got {item:?}");
        };
        let host = row_fields
            .iter()
            .find(|field| field.name == "host")
            .unwrap();
        assert!(host.required, "`host` is required inside each row");
        assert_eq!(host.path, "spec.rules.host");
        let ports = row_fields
            .iter()
            .find(|field| field.name == "ports")
            .unwrap();
        assert_eq!(
            ports.kind,
            FieldKind::Array(Box::new(FieldKind::Integer {
                minimum: None,
                maximum: None
            }))
        );

        let labels = fields.iter().find(|field| field.name == "labels").unwrap();
        assert_eq!(labels.kind, FieldKind::Map(Box::new(FieldKind::String)));

        // The two crash-prone extensions must resolve to a control, not panic the walker.
        let raw = fields.iter().find(|field| field.name == "raw").unwrap();
        assert_eq!(raw.kind, FieldKind::Raw);
        let port = fields.iter().find(|field| field.name == "port").unwrap();
        assert_eq!(port.kind, FieldKind::IntOrString);
    }

    #[test]
    fn schema_from_crd_prefers_the_storage_version_among_served_ones() {
        let crd = json!({
            "spec": {
                "versions": [
                    {"name": "v1alpha1", "served": true, "storage": false, "schema": {"openAPIV3Schema": {"description": "old"}}},
                    {"name": "v1", "served": true, "storage": true, "schema": {"openAPIV3Schema": {"description": "current"}}},
                    {"name": "v1beta1", "served": false, "storage": false, "schema": {"openAPIV3Schema": {"description": "unserved"}}}
                ]
            }
        });
        let schema = schema_from_crd(&crd).expect("a served storage version exists");
        assert_eq!(
            schema.get("description").and_then(Value::as_str),
            Some("current")
        );
    }

    #[test]
    fn a_built_in_kind_has_no_crd_schema() {
        // No `spec.versions` at all, the shape a built-in's discovery entry has.
        assert!(schema_from_crd(&json!({"spec": {}})).is_none());
        assert!(schema_from_crd(&json!({})).is_none());
    }

    #[test]
    fn a_filled_form_round_trips_with_no_invented_nulls() {
        let schema = scalar_schema();
        let spec_prop = schema.get("properties").unwrap().get("spec").unwrap();
        let fields = fields_from_schema(spec_prop, "spec");
        let mut form = FormState::new(fields);

        // `paused` is left unset on purpose: it is optional and the user never touched it.
        form.set("spec.size", json!("medium"));
        form.set("spec.replicas", json!(3));

        let resource = form.to_resource("demo.io/v1", "Widget", "my-widget", Some("demo"));
        let expected: Value = serde_yaml_ng::from_str(
            "apiVersion: demo.io/v1\nkind: Widget\nmetadata:\n  name: my-widget\n  namespace: demo\nspec:\n  size: medium\n  replicas: 3\n",
        )
        .expect("fixture parses");
        assert_eq!(resource, expected);

        // No key was invented for the field the user never set.
        assert!(resource["spec"].get("paused").is_none());
    }

    #[test]
    fn a_rejected_write_keeps_the_values_and_the_message_verbatim() {
        let form_fields = fields_from_schema(
            scalar_schema()
                .get("properties")
                .unwrap()
                .get("spec")
                .unwrap(),
            "spec",
        );
        let mut form = FormState::new(form_fields);
        form.set("spec.size", json!("medium"));
        form.set("spec.replicas", json!(99));

        let before = form.values.clone();
        form.rejected("spec.replicas: Invalid value: 99: must be no more than 10");

        assert_eq!(form.phase, FormPhase::Rejected);
        assert_eq!(
            form.values, before,
            "the contents are untouched by a refusal"
        );
        assert_eq!(
            form.message.as_deref(),
            Some("spec.replicas: Invalid value: 99: must be no more than 10")
        );
    }

    #[test]
    fn a_kind_without_a_crd_schema_yields_no_fields() {
        // `fields_from_schema` on an empty/missing-properties schema (what the form
        // path gets for a built-in with no CRD) returns nothing to render, which is
        // the signal the caller uses to fall back to the plain YAML editor.
        assert!(fields_from_schema(&json!({}), "").is_empty());
    }

    /// The field tree the form renders for a fixture: its `spec` properties.
    fn fields_of(schema: &Value) -> Vec<Field> {
        let spec_prop = schema.get("properties").unwrap().get("spec").unwrap();
        fields_from_schema(spec_prop, "spec")
    }

    #[test]
    fn an_array_row_writes_a_real_position_and_leaves_no_empty_list_behind() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.apply(Change::Name("my-widget".into()));

        // Exactly what the controls do: Add, then type into the object row and into the
        // nested list inside it.
        form.apply(Change::AddRow("spec.rules".into()));
        form.apply(Change::Set {
            path: "spec.rules[0].host".into(),
            value: json!("example.com"),
        });
        form.apply(Change::AddRow("spec.rules[0].ports".into()));
        form.apply(Change::Set {
            path: "spec.rules[0].ports[0]".into(),
            value: json!(80),
        });

        let resource = form.to_resource(
            "demo.io/v1",
            "Widget",
            &form.name,
            form.namespace.as_deref(),
        );
        assert_eq!(
            resource.pointer("/spec/rules"),
            Some(&json!([{ "host": "example.com", "ports": [80] }])),
            "`rules` is a list whose first row is an object, not a key named `rules[0]`"
        );

        // A second row goes to index 1, and dropping it leaves row 0 in place.
        form.apply(Change::AddRow("spec.rules".into()));
        form.apply(Change::Set {
            path: "spec.rules[1].host".into(),
            value: json!("backup.example.com"),
        });
        form.apply(Change::RemoveRow {
            path: "spec.rules".into(),
            index: 1,
        });
        assert_eq!(
            form.values.pointer("/spec/rules"),
            Some(&json!([{ "host": "example.com", "ports": [80] }])),
            "dropping the second row leaves the first at index 0"
        );

        // Emptying the list removes it, so a required list the user cleared cannot
        // serialise as an invented `[]`.
        form.apply(Change::RemoveRow {
            path: "spec.rules".into(),
            index: 0,
        });
        assert!(form.values.pointer("/spec/rules").is_none());
        let emptied = form.to_resource(
            "demo.io/v1",
            "Widget",
            &form.name,
            form.namespace.as_deref(),
        );
        assert!(emptied.pointer("/spec/rules").is_none());
        assert!(!emptied.to_string().contains("[]"));
    }

    #[test]
    fn a_map_entry_is_editable_and_the_form_can_add_one() {
        let mut form = FormState::new(fields_of(&nested_schema()));

        form.apply(Change::AddEntry("spec.labels".into()));
        form.apply(Change::Set {
            path: entry_path("spec.labels", "key"),
            value: json!("value"),
        });
        form.apply(Change::AddEntry("spec.labels".into()));
        assert_eq!(
            form.values.pointer("/spec/labels"),
            Some(&json!({ "key": "value", "key2": "" })),
            "the second add must not overwrite the first entry"
        );

        form.apply(Change::Set {
            path: entry_path("spec.labels", "key2"),
            value: json!("other"),
        });
        form.apply(Change::RenameEntry {
            path: "spec.labels".into(),
            from: "key".into(),
            to: "team".into(),
        });
        // A key containing dots stays one entry, which is why entry paths quote it.
        form.apply(Change::Set {
            path: entry_path("spec.labels", "app.kubernetes.io/name"),
            value: json!("kite"),
        });
        form.apply(Change::Name("my-widget".into()));

        let resource = form.to_resource(
            "demo.io/v1",
            "Widget",
            &form.name,
            form.namespace.as_deref(),
        );
        let labels = resource
            .pointer("/spec/labels")
            .and_then(Value::as_object)
            .expect("labels is a map");
        assert_eq!(labels.get("team"), Some(&json!("value")));
        assert_eq!(labels.get("key2"), Some(&json!("other")));
        assert_eq!(labels.get("app.kubernetes.io/name"), Some(&json!("kite")));
    }

    #[test]
    fn the_name_and_namespace_land_in_metadata_and_a_blank_name_blocks_create() {
        let mut form = FormState::new(fields_of(&scalar_schema()));
        assert!(!form.can_submit(), "a blank name keeps Create disabled");

        form.apply(Change::Name("   ".into()));
        assert!(!form.can_submit(), "whitespace is not a name");

        form.apply(Change::Name("my-widget".into()));
        assert!(form.can_submit(), "a name arms Create");
        form.apply(Change::Namespace("demo".into()));
        form.apply(Change::Set {
            path: "spec.size".into(),
            value: json!("medium"),
        });

        let resource = form.to_resource(
            "demo.io/v1",
            "Widget",
            &form.name,
            form.namespace.as_deref(),
        );
        assert_eq!(
            resource.pointer("/metadata/name").and_then(Value::as_str),
            Some("my-widget")
        );
        assert_eq!(
            resource
                .pointer("/metadata/namespace")
                .and_then(Value::as_str),
            Some("demo")
        );
        assert!(
            resource.pointer("/spec").is_some(),
            "the spec still rides along"
        );

        // Blank namespace means cluster-scoped: the key is never written.
        form.apply(Change::Namespace(String::new()));
        let cluster_scoped = form.to_resource(
            "demo.io/v1",
            "Widget",
            &form.name,
            form.namespace.as_deref(),
        );
        assert!(cluster_scoped.pointer("/metadata/namespace").is_none());
    }

    #[test]
    fn the_int_or_string_toggle_switches_the_type_the_resource_carries() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.set("spec.port", json!("8080"));
        assert_eq!(form.values.pointer("/spec/port"), Some(&json!("8080")));

        form.apply(Change::ToggleType("spec.port".into()));
        assert_eq!(
            form.values.pointer("/spec/port"),
            Some(&json!(8080)),
            "the toggle stores a real number, not the text `8080`"
        );

        form.apply(Change::ToggleType("spec.port".into()));
        assert_eq!(
            form.values.pointer("/spec/port"),
            Some(&json!("8080")),
            "and back to a string"
        );

        // Text a number cannot hold stays a string rather than being coerced away.
        form.set("spec.port", json!("http"));
        form.apply(Change::ToggleType("spec.port".into()));
        assert_eq!(form.values.pointer("/spec/port"), Some(&json!("http")));

        form.apply(Change::Name("my-widget".into()));
        form.apply(Change::ToggleType("spec.port".into()));
        form.set("spec.port", json!("9090"));
        form.apply(Change::ToggleType("spec.port".into()));
        let resource = form.to_resource(
            "demo.io/v1",
            "Widget",
            &form.name,
            form.namespace.as_deref(),
        );
        assert_eq!(resource.pointer("/spec/port"), Some(&json!(9090)));
    }

    #[test]
    fn a_built_in_opens_the_editor_and_a_crd_opens_the_form() {
        // No CRD at all is what a built-in kind looks like from here.
        assert_eq!(creation_surface(None), Surface::Editor);
        // A CRD whose schema describes nothing to render keeps the editor too.
        assert_eq!(creation_surface(Some(&json!({}))), Surface::Editor);
        assert_eq!(
            creation_surface(Some(&json!({ "properties": {} }))),
            Surface::Editor
        );

        let crd = json!({
            "spec": {
                "versions": [{
                    "name": "v1",
                    "served": true,
                    "storage": true,
                    "schema": { "openAPIV3Schema": nested_schema() }
                }]
            }
        });
        let schema = schema_from_crd(&crd).expect("a served storage version exists");
        assert_eq!(creation_surface(Some(&schema)), Surface::Form);
    }

    #[test]
    fn a_422_arrives_through_submit_and_keeps_every_typed_field() {
        const REJECTION: &str = "spec.replicas: Invalid value: 99: must be no more than 10";

        let mut form = FormState::new(fields_of(&scalar_schema()));
        form.apply(Change::Name("my-widget".into()));
        form.set("spec.size", json!("medium"));
        form.set("spec.replicas", json!(99));
        let typed = form.values.clone();

        // What the transport does with a 422: hand the apiserver's own text back.
        let outcome = form.submit("demo.io/v1", "Widget", |resource| {
            assert_eq!(
                resource.pointer("/metadata/name").and_then(Value::as_str),
                Some("my-widget"),
                "submit sends the name the controls collected"
            );
            assert_eq!(resource.pointer("/spec/replicas"), Some(&json!(99)));
            Err(REJECTION.to_owned())
        });

        assert_eq!(outcome, Err(REJECTION.to_owned()));
        assert_eq!(form.phase, FormPhase::Rejected);
        assert_eq!(
            form.message.as_deref(),
            Some(REJECTION),
            "the message is shown verbatim, not reworded"
        );
        assert_eq!(form.values, typed, "a refusal never clears what was typed");
        assert!(form.can_submit(), "Retry stays available after a refusal");

        // Retry re-sends the same values, so nothing has to be retyped.
        let retry = form.submit("demo.io/v1", "Widget", |resource| {
            assert_eq!(resource.pointer("/spec/replicas"), Some(&json!(99)));
            Ok(())
        });
        assert_eq!(retry, Ok(()));
        assert_eq!(form.phase, FormPhase::Applied);
        assert_eq!(form.values, typed);
    }

    #[test]
    fn integer_input_stores_as_i64_not_f64() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.set("spec.rules[0].ports[0]", json!(3));
        assert_eq!(
            form.values.pointer("/spec/rules/0/ports/0"),
            Some(&json!(3)),
            "integer 3 stores as JSON 3, not 3.0"
        );
    }

    #[test]
    fn int_or_string_toggle_stores_integers_not_floats() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.set("spec.port", json!("8080"));
        form.apply(Change::ToggleType("spec.port".into()));
        assert_eq!(
            form.values.pointer("/spec/port"),
            Some(&json!(8080)),
            "toggle from string stores 8080 as integer, not 8080.0"
        );
        form.apply(Change::ToggleType("spec.port".into()));
        assert_eq!(
            form.values.pointer("/spec/port"),
            Some(&json!("8080")),
            "toggle back to string stores \"8080\", not \"8080.0\""
        );
    }

    #[test]
    fn object_array_row_starts_as_empty_object_not_null() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.apply(Change::AddRow("spec.rules".into()));
        let row = form.values.pointer("/spec/rules/0");
        assert_eq!(
            row,
            Some(&json!({})),
            "new row is an empty object so spec: [null] is never sent"
        );
    }

    #[test]
    fn deleting_one_array_element_does_not_delete_siblings() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.apply(Change::AddRow("spec.rules".into()));
        form.apply(Change::Set {
            path: "spec.rules[0].host".into(),
            value: json!("rule0.example.com"),
        });
        form.apply(Change::AddRow("spec.rules[0].ports".into()));
        form.apply(Change::Set {
            path: "spec.rules[0].ports[0]".into(),
            value: json!(8080),
        });
        form.apply(Change::RemoveRow {
            path: "spec.rules[0].ports".into(),
            index: 0,
        });
        assert_eq!(
            form.values.pointer("/spec/rules/0/host"),
            Some(&json!("rule0.example.com")),
            "removing the port does not remove the rule or its host"
        );
        assert!(
            form.values.pointer("/spec/rules/0/ports").is_none(),
            "emptied array is pruned"
        );
    }

    #[test]
    fn rename_entry_refuses_empty_key() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.apply(Change::AddEntry("spec.labels".into()));
        form.apply(Change::Set {
            path: entry_path("spec.labels", "key"),
            value: json!("value"),
        });
        let before = form.values.clone();
        let result = form.rename_entry("spec.labels", "key", "");
        assert!(!result, "rename to empty key is refused");
        assert_eq!(
            form.values, before,
            "object untouched when rename is rejected"
        );
    }

    #[test]
    fn rename_entry_refuses_to_overwrite_existing_key() {
        let mut form = FormState::new(fields_of(&nested_schema()));
        form.apply(Change::AddEntry("spec.labels".into()));
        form.apply(Change::Set {
            path: entry_path("spec.labels", "key"),
            value: json!("value1"),
        });
        form.apply(Change::AddEntry("spec.labels".into()));
        form.apply(Change::Set {
            path: entry_path("spec.labels", "key2"),
            value: json!("value2"),
        });
        let before = form.values.clone();
        let result = form.rename_entry("spec.labels", "key", "key2");
        assert!(!result, "rename to existing key is refused");
        assert_eq!(
            form.values, before,
            "object untouched when rename would overwrite"
        );
    }

    #[test]
    fn to_resource_does_not_overwrite_name_or_namespace() {
        let mut form = FormState::new(fields_of(&scalar_schema()));
        form.apply(Change::Name("user-name".into()));
        form.apply(Change::Namespace("user-ns".into()));
        form.set("spec.size", json!("medium"));

        let resource = form.to_resource("demo.io/v1", "Widget", "user-name", Some("user-ns"));
        assert_eq!(
            resource.pointer("/metadata/name").and_then(Value::as_str),
            Some("user-name"),
            "name is preserved, not silently changed"
        );
        assert_eq!(
            resource
                .pointer("/metadata/namespace")
                .and_then(Value::as_str),
            Some("user-ns"),
            "namespace is preserved, not silently changed"
        );
    }
}
