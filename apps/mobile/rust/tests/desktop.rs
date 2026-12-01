//! Driven by native/qa/mobile_library.py while a real desktop grants/revokes worktrees.
use anyhow::{Context, Result, ensure};
use pi_mobile_native::PairOffer;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use x25519_dalek::StaticSecret;

#[test]
#[ignore = "requires the isolated desktop pairing workflow"]
fn paired_desktop() -> Result<()> {
    let read_env_file =
        |key| -> Result<String> { Ok(std::fs::read_to_string(std::env::var(key)?)?) };
    let f: Value = serde_json::from_str(&read_env_file("PI_MOBILE_LIBRARY_FIXTURE")?)?;
    let offer = PairOffer::decode(&read_env_file("PI_MOBILE_TEST_LINK")?)?;
    let identity = StaticSecret::from(pi_remote_protocol::random::<32>()?);
    let paired = offer.connect(&identity, "Rust companion acceptance")?;
    let device = paired.peer.device_id.clone();
    drop(paired);
    let mut client = offer
        .host
        .reconnect(&identity, "Rust companion acceptance")?;
    ensure!(client.peer.device_id == device && client.peer.host_id == offer.host.host_id);
    let mut events = Vec::new();
    for stage in io::stdin().lock().lines() {
        let stage = stage?;
        let mut call = |m: &str, p: Value| {
            client.call(m, p, |name, params| events.push((name.to_owned(), params)))
        };
        match stage.as_str() {
            "none" => {
                ensure!(call("project.list", json!({}))?["projects"] == json!([]));
                ensure!(call("session.watchList", json!({}))?["sessions"] == json!([]));
                ensure!(call("session.open", json!({"sessionKey":f["mainSession"]})).is_err());
            }
            "main" => {
                ensure!(call("project.list", json!({}))?["projects"][0]["id"] == f["main"]);
                ensure!(
                    call("session.watchList", json!({"projectId":f["main"]}))?["sessions"]
                        .as_array()
                        .context("session listing")?
                        .len()
                        == 2
                );
                let snapshot = call("session.open", json!({"sessionKey":f["mainSession"]}))?;
                ensure!(
                    snapshot["hasOlder"] == true
                        && snapshot["turns"][19]["answer"] == "SAVED-FINAL-ANSWER"
                );
                let page = call(
                    "turn.page",
                    json!({"sessionKey":f["mainSession"],"before":"u5","limit":3}),
                )?;
                ensure!(page["turns"][0]["anchor"] == "u2");
                let detail = call(
                    "turn.toolDetail",
                    json!({"sessionKey":f["mainSession"],"toolCallId":"codemode-nested"}),
                )?;
                ensure!(
                    detail["node"]["fields"]["calls"] == 3 && detail["node"]["fields"]["add"] == 2
                );
                ensure!(
                    detail["output"]
                        .as_str()
                        .context("Codemode tail")?
                        .chars()
                        .count()
                        == 4096
                );
                ensure!(
                    call(
                        "turn.toolDetail",
                        json!({"sessionKey":f["privateSession"],"toolCallId":"saved-call"})
                    )
                    .is_err()
                );
            }
            "refresh" => {
                ensure!(
                    call("session.watchList", json!({"projectId":f["main"]}))?["sessions"]
                        .as_array()
                        .context("session listing")?
                        .len()
                        == 1
                );
            }
            "two" => {
                ensure!(
                    call("project.list", json!({}))?["projects"]
                        .as_array()
                        .context("two projects")?
                        .len()
                        == 2
                );
                ensure!(
                    call("session.open", json!({"sessionKey":f["childSession"]}))?["turns"][0]["answer"]
                        == "CHILD-ANSWER"
                );
            }
            "child" => {
                ensure!(call("session.open", json!({"sessionKey":f["mainSession"]})).is_err());
                ensure!(
                    call(
                        "turn.toolDetail",
                        json!({"sessionKey":f["mainSession"],"toolCallId":"archived-call"})
                    )
                    .is_err()
                );
                ensure!(events.iter().any(|(m, _)| m == "sessions.update"));
            }
            _ => anyhow::bail!("Unknown fixture stage"),
        }
        println!("PASS {stage}");
        io::stdout().flush()?;
    }
    Ok(())
}
