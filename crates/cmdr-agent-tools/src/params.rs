//! Reading typed fields off a call's params. The host's schema gate has already refused an
//! undeclared property; it reads no types, so a handler still refuses a wrong shape here.

use serde_json::Value;

use crate::ctx::ToolFailure;

/// An optional list of strings, absent when `key` is missing or null. A present value that isn't
/// all strings refuses: the gate reads no types, and a handler that took "not an array" for "not
/// given" acts on something nobody named (`tag clear` on the whole selection).
pub fn string_list_param(params: &Value, key: &str) -> Result<Option<Vec<String>>, ToolFailure> {
    let wrong_shape = || ToolFailure::invalid_params(format!("'{key}' must be an array of strings"));
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string).ok_or_else(wrong_shape))
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(wrong_shape()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_missing_or_null_list_is_absent() {
        assert_eq!(string_list_param(&json!({}), "ids"), Ok(None));
        assert_eq!(string_list_param(&json!({ "ids": null }), "ids"), Ok(None));
    }

    #[test]
    fn a_list_of_strings_reads_back() {
        assert_eq!(
            string_list_param(&json!({ "ids": ["a", "b"] }), "ids"),
            Ok(Some(vec!["a".to_string(), "b".to_string()]))
        );
    }

    #[test]
    fn a_wrong_shape_refuses() {
        for value in [json!({ "ids": "a" }), json!({ "ids": [1] })] {
            let refusal = string_list_param(&value, "ids").expect_err("a wrong shape refuses");
            assert_eq!(refusal.message, "'ids' must be an array of strings");
        }
    }
}
