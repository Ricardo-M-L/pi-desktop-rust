//! Wire contract shared with the Pi desktop extension adapter.
use serde_json::Value;

pub fn rows(request: &Value) -> Option<&[Value]> {
    if request["method"] != "custom" || request["kind"] != "ask_user_question" {
        return None;
    }
    let rows = request["questions"].as_array()?;
    let valid = !rows.is_empty()
        && rows.iter().all(|q| {
            q["question"].is_string()
                && q["options"]
                    .as_array()
                    .is_some_and(|xs| xs.iter().all(|o| o["label"].is_string()))
        });
    valid.then_some(rows.as_slice())
}

pub fn accepts(request: &Value, result: &Value) -> bool {
    let Some(questions) = rows(request) else {
        return false;
    };
    let Some(answers) = result["answers"].as_array() else {
        return false;
    };
    result["cancelled"] == false
        && answers.len() == questions.len()
        && questions
            .iter()
            .zip(answers)
            .enumerate()
            .all(|(i, (q, a))| {
                if a["questionIndex"].as_u64() != Some(i as u64) || a["question"] != q["question"] {
                    return false;
                }
                let options = q["options"].as_array().unwrap();
                match a["kind"].as_str() {
                    Some("custom") => a["answer"].as_str().is_some_and(|x| !x.trim().is_empty()),
                    Some("option") => {
                        q["multiSelect"] != true
                            && options.iter().any(|o| o["label"] == a["answer"])
                    }
                    Some("multi") => {
                        q["multiSelect"] == true
                            && a.get("answer").is_some_and(Value::is_null)
                            && a["selected"].as_array().is_some_and(|xs| {
                                !xs.is_empty()
                                    && options
                                        .iter()
                                        .map(|o| &o["label"])
                                        .filter(|label| xs.contains(label))
                                        .eq(xs.iter())
                            })
                    }
                    _ => false,
                }
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validate_the_index_question_and_order_before_resolving_a_remote_dialog() {
        let request = json!({"method":"custom","kind":"ask_user_question","questions":[
            {"question":"Target?","options":[{"label":"Demo"},{"label":"Live"}]},
            {"question":"Checks?","multiSelect":true,"options":[{"label":"A"},{"label":"B"}]}]});
        let good = json!({"cancelled":false,"answers":[{"questionIndex":0,"question":"Target?","kind":"option","answer":"Live"},
            {"questionIndex":1,"question":"Checks?","kind":"multi","answer":null,"selected":["A","B"]}]});
        assert!(accepts(&request, &good));
        for (field, value) in [
            ("selected", json!(["B", "A"])),
            ("selected", json!(["A", "A"])),
            ("selected", json!([])),
            ("questionIndex", json!(0)),
            ("question", json!("Another?")),
            ("answer", json!("A")),
        ] {
            let mut bad = good.clone();
            bad["answers"][1][field] = value;
            assert!(!accepts(&request, &bad));
        }
        let mut custom = good;
        custom["answers"][0]["kind"] = "custom".into();
        custom["answers"][0]["answer"] = "Other".into();
        assert!(accepts(&request, &custom));
        custom["answers"][0]["answer"] = " ".into();
        assert!(!accepts(&request, &custom));
    }
}
