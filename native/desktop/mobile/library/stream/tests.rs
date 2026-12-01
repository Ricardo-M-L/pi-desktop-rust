use super::*;
use crate::sessions::Row;

#[test]
fn replay_reports_event_and_memory_evictions_without_advancing_the_cursor() {
    let mut session = Session::new(Path::new("project"), 0);
    for _ in 0..=RING_MAX {
        session.publish(json!({"op":"session.state","state":{"running":false}}));
    }
    assert!(session.after(0, BATCH).is_none());
    assert_eq!(session.after(1, usize::MAX).unwrap().len(), RING_MAX);
    assert_eq!(session.after(session.seq, BATCH).unwrap().len(), 0);
    assert!(session.after(session.seq + 1, BATCH).is_none());
    session.publish(json!({"op":"text.append","delta":"x".repeat(RING_BYTES)}));
    assert!(session.evicted && session.ring.is_empty());
    assert_eq!(session.bytes, 0);
}

#[test]
fn only_adjacent_appends_for_the_same_target_share_a_frame() {
    let mut session = Session::new(Path::new("project"), 0);
    for (turn, target, delta) in [
        ("one", "answer", "A"),
        ("one", "answer", "B"),
        ("one", "thought", "C"),
        ("two", "thought", "D"),
    ] {
        session.publish(json!({"op":"text.append","turnId":turn,"ref":target,"delta":delta}));
    }
    let patches = coalesce(session.after(0, BATCH).unwrap());
    assert_eq!(patches.len(), 3);
    assert_eq!(
        (patches[0]["seq"].as_u64(), patches[0]["seqTo"].as_u64()),
        (Some(1), Some(2))
    );
    assert_eq!(patches[0]["delta"], "AB");
    assert_eq!(session.after(1, 1).unwrap()[0]["delta"], "B");
}

#[test]
fn replaced_and_unshared_sessions_drop_previous_content_and_cursors() {
    let streams = Streams::default();
    let file = Path::new("chats/one.jsonl");
    let old = Path::new("first");
    let new = Path::new("second");
    let key = path_key(file);
    let cursor = json!({"epoch":"host","seq":1});
    let snapshot =
        || json!({"kind":"snapshot","epoch":"host","turns":[],"state":{"running":false}});
    {
        let mut store = streams.0.lock().unwrap();
        let entry = store.session(&key, old);
        entry.publish(json!({"op":"text.append","delta":"old text"}));
        store
            .peers
            .insert(10, (key, Arc::new(Poller::new().unwrap())));
    }
    let mut result = snapshot();
    streams.open(new, file, Some(&cursor), &mut result);
    assert_eq!(result["kind"], "snapshot");
    assert_eq!(result["resync"], "gap");
    assert!(streams.0.lock().unwrap().peers.is_empty());
    assert!(streams.replay(old, file, &cursor, "host").is_none());
    let after_move = json!({"epoch":"host","seq":result["seq"]});
    assert!(streams.replay(new, file, &after_move, "host").is_some());
    streams.restrict(&[], &[]);
    let mut result = snapshot();
    streams.open(new, file, Some(&after_move), &mut result);
    assert_eq!(result["resync"], "gap");
    assert!(!result.to_string().contains("old text"));
}

#[test]
fn enabling_sharing_during_generation_seeds_the_prefix_only_once() {
    let root = PathBuf::from("workspace");
    let paths = Paths {
        desktop: root.join("profile"),
        agent: root.join("agent"),
    };
    let cards = Cards::new(&paths, &root);
    let mut chat = Chat::new(root.clone(), None, "Live".into());
    let mut user = Row::message(&json!({"role":"user","content":"Question"}));
    user.id = "stored-user".into();
    chat.tail.push(user);
    chat.partial = "First".into();
    chat.busy = true;
    let mut p = projector::Projector::default();
    assert_eq!(p.seed(&chat, &cards, 100).len(), 2);
    assert!(p.seed(&chat, &cards, 101).is_empty());
    p.apply(
        &Event::Delta {
            thinking: false,
            text: " second".into(),
        },
        &cards,
        102,
    );
    assert_eq!(p.turn.as_ref().unwrap()["anchor"], "stored-user");
    assert_eq!(p.turn.as_ref().unwrap()["answer"], "First second");
    p.apply(&Event::Record(json!({"type":"agent_end"})), &cards, 103);
    assert_eq!(p.turn.as_ref().unwrap()["status"], "done");
    assert_eq!(p.state["running"], false);
    let patches = p.apply(
        &Event::Record(
            json!({"type":"response","success":true,"command":"navigate_tree","data":{}}),
        ),
        &cards,
        104,
    );
    assert_eq!(patches[0]["op"], "timeline.reset");
    assert!(p.turn.is_none());
}
