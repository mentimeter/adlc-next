//! A fail-closed validator for the subset used by the ticket schema.
use crate::pattern::Pattern;
use serde_json::Value;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Debug, Default)]
struct Node {
    reference: Option<Box<Node>>,
    types: Vec<String>,
    constant: Option<Value>,
    enumeration: Option<Vec<Value>>,
    properties: BTreeMap<String, Node>,
    required: Vec<String>,
    closed: bool,
    items: Option<Box<Node>>,
    min_length: Option<u64>,
    min_items: Option<u64>,
    max_length: Option<u64>,
    max_items: Option<u64>,
    minimum: Option<u64>,
    one_of: Vec<Node>,
    not: Option<Box<Node>>,
    pattern: Option<Pattern>,
}

#[derive(Debug)]
pub struct Schema(Node);
#[derive(Debug)]
pub struct Violation {
    pub pointer: String,
    pub message: String,
}

impl Schema {
    pub fn parse(text: &str) -> Result<Self, String> {
        let root: Value = serde_json::from_str(text)
            .map_err(|e| format!("Invalid schema JSON: {e}. Fix the schema."))?;
        Ok(Self(compile(&root, &root, &mut Vec::new())?))
    }
    pub fn validate(&self, value: &Value) -> Vec<Violation> {
        let mut problems = Vec::new();
        validate(&self.0, value, "", &mut problems);
        problems
    }
}

fn strings(value: &Value) -> Result<Vec<String>, String> {
    value
        .as_array()
        .ok_or("Expected an array of strings.")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(String::from)
                .ok_or("Expected a string.".into())
        })
        .collect()
}

fn compile(value: &Value, root: &Value, refs: &mut Vec<String>) -> Result<Node, String> {
    let object = value
        .as_object()
        .ok_or("A schema must be an object. Fix the schema.")?;
    let mut node = Node::default();
    for (key, value) in object {
        match key.as_str() {
            "$schema" | "$id" | "title" | "description" => {
                value
                    .as_str()
                    .ok_or_else(|| format!("`{key}` must be a string."))?;
            }
            "$defs" | "properties" => {
                let entries = value
                    .as_object()
                    .ok_or_else(|| format!("`{key}` must be an object."))?;
                for (name, value) in entries {
                    let child = compile(value, root, refs)?;
                    if key == "properties" {
                        node.properties.insert(name.clone(), child);
                    }
                }
            }
            "$ref" => {
                let reference = value.as_str().ok_or("$ref must be a string.")?;
                let pointer = reference
                    .strip_prefix("#/$defs/")
                    .ok_or("Only local $defs references are supported.")?;
                if pointer.contains('/') || refs.iter().any(|r| r == reference) {
                    return Err("Recursive or non-local schema reference. Use an acyclic local $defs reference.".into());
                }
                let target = root
                    .pointer(&reference[1..])
                    .ok_or("Missing local schema reference.")?;
                refs.push(reference.into());
                node.reference = Some(Box::new(compile(target, root, refs)?));
                refs.pop();
            }
            "type" => {
                node.types = if let Some(t) = value.as_str() {
                    vec![t.into()]
                } else {
                    strings(value)?
                };
                if node.types.is_empty()
                    || node.types.iter().any(|t| {
                        ![
                            "object", "array", "string", "number", "integer", "boolean", "null",
                        ]
                        .contains(&t.as_str())
                    })
                {
                    return Err("Unknown or empty schema type. Use a JSON type.".into());
                }
            }
            "const" => node.constant = Some(value.clone()),
            "enum" => {
                let values = value
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .ok_or("enum must be a nonempty array.")?;
                node.enumeration = Some(values.clone());
            }
            "required" => node.required = strings(value)?,
            "additionalProperties" if value == &Value::Bool(false) => node.closed = true,
            "additionalProperties" => {
                return Err(
                    "Only additionalProperties: false is supported. Fix the schema.".into(),
                );
            }
            "items" => node.items = Some(Box::new(compile(value, root, refs)?)),
            "oneOf" => {
                node.one_of = value
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .ok_or("oneOf must be a nonempty array.")?
                    .iter()
                    .map(|v| compile(v, root, refs))
                    .collect::<Result<_, _>>()?;
            }
            "not" => node.not = Some(Box::new(compile(value, root, refs)?)),
            "maxLength" => {
                node.max_length = Some(
                    value
                        .as_u64()
                        .ok_or("maxLength must be a nonnegative integer.")?,
                )
            }
            "maxItems" => {
                node.max_items = Some(
                    value
                        .as_u64()
                        .ok_or("maxItems must be a nonnegative integer.")?,
                )
            }
            "minimum" => {
                node.minimum = Some(
                    value
                        .as_u64()
                        .ok_or("minimum must be a nonnegative integer.")?,
                )
            }
            "minLength" => {
                node.min_length = Some(
                    value
                        .as_u64()
                        .ok_or("minLength must be a nonnegative integer.")?,
                )
            }
            "minItems" => {
                node.min_items = Some(
                    value
                        .as_u64()
                        .ok_or("minItems must be a nonnegative integer.")?,
                )
            }
            "pattern" => {
                node.pattern = Some(Pattern::parse(
                    value.as_str().ok_or("pattern must be a string.")?,
                )?)
            }
            _ => {
                return Err(format!(
                    "Unsupported schema keyword `{key}`. Remove it or extend the validator first."
                ));
            }
        }
    }
    Ok(node)
}

fn child_pointer(parent: &str, name: &str) -> String {
    format!("{parent}/{}", name.replace('~', "~0").replace('/', "~1"))
}
fn validate(node: &Node, value: &Value, pointer: &str, out: &mut Vec<Violation>) {
    let mut report = |message: String| {
        out.push(Violation {
            pointer: pointer.into(),
            message,
        })
    };
    if !node.types.is_empty()
        && !node.types.iter().any(|t| match t.as_str() {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => {
                value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|n| n.fract() == 0.0)
            }
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => false,
        })
    {
        report(format!("Expected type {}.", node.types.join(" or ")));
    }
    if node.constant.as_ref().is_some_and(|c| c != value) {
        report("Value differs from const.".into());
    }
    if node
        .enumeration
        .as_ref()
        .is_some_and(|e| !e.contains(value))
    {
        report("Value is not in enum.".into());
    }
    if let Some(text) = value.as_str() {
        if node
            .max_length
            .is_some_and(|max| text.chars().count() as u64 > max)
        {
            report("String is too long.".into());
        }
        if node
            .min_length
            .is_some_and(|min| (text.chars().count() as u64) < min)
        {
            report("String is too short.".into());
        }
        if node.pattern.as_ref().is_some_and(|p| !p.matches(text)) {
            report("String does not match pattern.".into());
        }
    }
    if let Some(array) = value.as_array() {
        if node.max_items.is_some_and(|max| array.len() as u64 > max) {
            report("Array has too many items.".into());
        }
        if node.min_items.is_some_and(|min| (array.len() as u64) < min) {
            report("Array has too few items.".into());
        }
        if let Some(items) = &node.items {
            for (i, item) in array.iter().enumerate() {
                validate(items, item, &child_pointer(pointer, &i.to_string()), out);
            }
        }
    }
    if let Some(object) = value.as_object() {
        for key in &node.required {
            if !object.contains_key(key) {
                out.push(Violation {
                    pointer: child_pointer(pointer, key),
                    message: "Required field is missing.".into(),
                });
            }
        }
        for (key, value) in object {
            if let Some(property) = node.properties.get(key) {
                validate(property, value, &child_pointer(pointer, key), out);
            } else if node.closed {
                out.push(Violation {
                    pointer: child_pointer(pointer, key),
                    message: if node.properties.is_empty() {
                        "Unknown field. This object takes no fields.".into()
                    } else {
                        format!(
                            "Unknown field. Allowed fields: {}.",
                            node.properties
                                .keys()
                                .map(String::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    },
                });
            }
        }
    }
    if let Some(reference) = &node.reference {
        validate(reference, value, pointer, out);
    }
    if let Some(minimum) = node.minimum
        && value.as_f64().is_some_and(|n| n < minimum as f64)
    {
        out.push(Violation {
            pointer: pointer.into(),
            message: "Number is below minimum.".into(),
        });
    }
    let matches = |node: &Node| {
        let mut errors = Vec::new();
        validate(node, value, pointer, &mut errors);
        errors.is_empty()
    };
    if !node.one_of.is_empty() && node.one_of.iter().filter(|n| matches(n)).count() != 1 {
        out.push(Violation {
            pointer: pointer.into(),
            message: "Value must match exactly one alternative.".into(),
        });
    }
    if node.not.as_ref().is_some_and(|n| matches(n)) {
        out.push(Violation {
            pointer: pointer.into(),
            message: "Value matches a forbidden shape.".into(),
        });
    }
}

pub fn ticket() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        Schema::parse(crate::TICKET_SCHEMA).expect("the published ticket schema is supported")
    })
}
