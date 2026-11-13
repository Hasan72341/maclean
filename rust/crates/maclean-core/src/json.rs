use serde::Serialize;
use serde_json::Value;

/// Serialises a value the way Foundation's JSONEncoder does with
/// `[.prettyPrinted, .sortedKeys]`: two-space indentation, `" : "` between
/// keys and values, alphabetically sorted keys and escaped slashes.
pub fn to_pretty<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let value = serde_json::to_value(value)?;
    let mut out = String::new();
    write_value(&value, 0, &mut out);
    Ok(out)
}

fn write_value(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(string) => write_string(string, out),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[\n\n");
                push_indent(indent, out);
                out.push(']');
                return;
            }
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                push_indent(indent + 2, out);
                write_value(item, indent + 2, out);
                if index + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{\n\n");
                push_indent(indent, out);
                out.push('}');
                return;
            }
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push_str("{\n");
            for (index, key) in keys.iter().enumerate() {
                push_indent(indent + 2, out);
                write_string(key, out);
                out.push_str(" : ");
                write_value(&map[*key], indent + 2, out);
                if index + 1 < keys.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push('}');
        }
    }
}

fn push_indent(indent: usize, out: &mut String) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn write_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_foundation_layout() {
        let value = json!({"b": 1, "a": [json!({"x": "/tmp/y"})], "c": []});
        let text = to_pretty(&value).unwrap();
        assert_eq!(
            text,
            "{\n  \"a\" : [\n    {\n      \"x\" : \"\\/tmp\\/y\"\n    }\n  ],\n  \"b\" : 1,\n  \"c\" : [\n\n  ]\n}"
        );
    }

    #[test]
    fn empty_object() {
        assert_eq!(to_pretty(&json!({})).unwrap(), "{\n\n}");
    }
}
