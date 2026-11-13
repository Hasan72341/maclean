use plist::{Dictionary, Value};
use std::path::Path;

pub fn dictionary(path: &Path) -> Option<Dictionary> {
    match Value::from_file(path).ok()? {
        Value::Dictionary(dict) => Some(dict),
        _ => None,
    }
}

pub fn string(key: &str, dictionary: &Dictionary) -> Option<String> {
    dictionary
        .get(key)?
        .as_string()
        .map(|value| value.to_string())
}

pub fn strings(key: &str, dictionary: &Dictionary) -> Vec<String> {
    dictionary
        .get(key)
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_string().map(|text| text.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn nested_dictionary(key: &str, dictionary: &Dictionary) -> Option<Dictionary> {
    dictionary.get(key)?.as_dictionary().cloned()
}
