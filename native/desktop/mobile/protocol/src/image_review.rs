//! The extension maps its four ordered labels to these stable choice values.
use serde_json::Value;

pub const CHOICES: [&str; 4] = ["approve", "revise", "reject", "cancel"];

pub fn options(request: &Value) -> Option<&[Value]> {
    let labels = request["options"].as_array()?;
    (request["method"] == "custom"
        && request["kind"] == "image_review"
        && request["image"].is_string()
        && request["title"].is_string()
        && request["question"].is_string()
        && request.get("context").is_none_or(Value::is_string)
        && request["allowFeedback"].is_boolean()
        && (1..=CHOICES.len()).contains(&labels.len())
        && labels.iter().all(Value::is_string))
    .then_some(labels)
}

pub fn accepts(request: &Value, result: &Value) -> bool {
    let Some(labels) = options(request) else {
        return false;
    };
    labels
        .iter()
        .zip(CHOICES)
        .any(|(label, choice)| result["choice"] == choice && &result["label"] == label)
        && result
            .get("feedback")
            .is_none_or(|v| request["allowFeedback"] == true && v.is_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn labels_follow_their_position_even_when_the_text_repeats() {
        let mut req = json!({"method":"custom","kind":"image_review","image":"x","title":"Art","question":"Ready?",
                             "allowFeedback":true,"options":["Try again","Okay","Try again","Close"]});
        for (i, choice) in CHOICES.iter().enumerate() {
            assert!(accepts(
                &req,
                &json!({"choice":choice,"label":req["options"][i],"feedback":"note"})
            ));
        }
        assert!(!accepts(&req, &json!({"choice":"approve","label":"Okay"})));
        assert!(!accepts(
            &req,
            &json!({"choice":"cancel","label":"unlisted"})
        ));
        req["allowFeedback"] = false.into();
        assert!(accepts(
            &req,
            &json!({"choice":"reject","label":"Try again"})
        ));
        assert!(!accepts(
            &req,
            &json!({"choice":"reject","label":"Try again","feedback":""})
        ));
        req["options"] = json!([]);
        assert!(options(&req).is_none());
    }
}
