//! Stage C part 3 exit criteria (`docs/ROADMAP.md`), the server's and the
//! pages' side: what the owner says on a page reaches the kernel as the
//! human's `say`, and the chat view draws the conversation as text, with a
//! card only from the kernel's events (D-90, FR-OWN-3). These run against a
//! stand-in kernel, on every platform; `chat_c3_dashboard.rs` and
//! `chat_c3_chatbot.rs` in the kernel's tests run the real one.

mod common;

use by_your_leave_dashboard::{Options, may_send};
use by_your_leave_protocol::human::HumanRequest;
use common::*;
use std::net::SocketAddr;

fn post(addr: SocketAddr, token: &str, path: &str, body: &str) -> Reply {
    send_body(
        addr,
        "POST",
        path,
        &[bearer(token), ("Content-Type", "application/json".into())],
        body,
    )
}

fn pages(name: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("pages")
            .join(name),
    )
    .unwrap()
    // A checkout on Windows may write the pages with CRLF line endings.
    .replace("\r\n", "\n")
}

/// What the owner types is sent as `say`, the human's, and nothing else; a
/// body with anything more, or nothing to say, is refused and sends nothing.
#[test]
fn what_the_owner_says_on_a_page_reaches_the_kernel_as_say() {
    let kernel = Stand::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let r = post(d.addr, &token, "/api/say", r#"{"text":"Write me a note"}"#);
    assert_eq!(r.status, 200, "{}", r.body);
    let said: Vec<HumanRequest> = kernel
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| matches!(r, HumanRequest::Say { .. }))
        .cloned()
        .collect();
    assert_eq!(
        said,
        vec![HumanRequest::Say {
            text: "Write me a note".into()
        }]
    );
    let before = kernel.requests.lock().unwrap().len();
    for bad in [
        r#"{"text":""}"#,
        r#"{}"#,
        r#"{"text":"x","as":"chatbot"}"#,
        r#"{"text":5}"#,
        r#"["text"]"#,
    ] {
        let r = post(d.addr, &token, "/api/say", bad);
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    assert_eq!(
        kernel.requests.lock().unwrap().len(),
        before,
        "a refused message sent something"
    );
    let r = get(d.addr, "/api/say", &[bearer(&token)]);
    assert_eq!(r.status, 405);
    // Saying decides nothing (D-65): the server may send it.
    assert!(may_send(&HumanRequest::Say { text: "x".into() }));
}

/// The chat view draws what the owner and the chatbot say as text, never as
/// a card or a control, and draws a card only for the kernel's own `chat.*`
/// events and the escalations of the status (FR-OWN-3, FR-AUTH-7). It reads
/// the conversation from the log, so every session shows the same one
/// (FR-OWN-1), and states which model the chatbot uses (FR-ENC-5).
#[test]
fn the_chat_view_draws_words_as_text_and_cards_only_from_the_kernel() {
    let js = pages("app.js");
    let start = js.find("function turn(e)").expect("the chat's turns");
    let end = start + js[start..].find("\n}\n").unwrap();
    let turn = &js[start..end];
    let case = |name: &str| {
        let at = turn
            .find(&format!("case '{name}':"))
            .unwrap_or_else(|| panic!("no case for {name}"));
        let rest = &turn[at + 1..];
        let next = rest.find("case '").unwrap_or(rest.len());
        rest[..next].to_owned()
    };
    for words in ["chat.said", "chat.replied"] {
        let c = case(words);
        assert!(c.contains("text(p.text"), "{words} is drawn as text: {c}");
        for card in [
            "card(",
            "kernelCard(",
            "'button'",
            "goalLink(",
            "eventLink(",
        ] {
            assert!(!c.contains(card), "{words} draws {card}: {c}");
        }
    }
    for kernel in [
        "chat.handled",
        "chat.goal_finished",
        "chat.refused",
        "chat.failed",
    ] {
        assert!(case(kernel).contains("kernelCard("), "{kernel}");
    }
    // Every other event, a model's included, is drawn as its type alone.
    assert!(
        turn.contains("default:\n      return el('div', { class: 'muted' }, text(e.event_type));")
    );
    // The conversation comes from the log; the cards waiting, from the
    // status; the statement of the model, from the status's `chatbot`.
    assert!(js.contains("'/api/search?type=chat.*"));
    assert!(js.contains("now.escalations.map(card)"));
    assert!(js.contains("chatbotLine(s.chatbot)"));
    assert!(js.contains("text(c.reader)"));
    let html = pages("index.html");
    assert!(html.contains("id=\"nav-chat\""));
}
