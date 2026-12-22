//! History by milestones (GIANO-23): one open revision per day that closes by itself, on an
//! export, by hand or on a new version, plus the light log of each item (`item_events`).
//! Port of tests/test_milestones.py (the CLI source is Python only; here the MCP's `chat`).

mod common;

use common::*;
use giano_core::domain::ItemStatus;
use giano_core::mcp::Server;
use giano_core::services::exports::{ClaudeOptions, HtmlOptions};
use giano_core::services::items::Archived;
use serde_json::json;

fn s(x: &str) -> String {
    x.to_string()
}

#[test]
fn every_change_of_the_day_goes_into_the_open_revision() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    g.items().set_status(a.item_id, ItemStatus::Approved).unwrap();
    let b = g.items().create(p.id, &make("B"), None).unwrap();
    g.items().link_pr(&[b.item_id], "https://github.com/o/r/pull/1", true).unwrap();
    g.items().archive(a.item_id).unwrap();
    let revs = g.items().revisions(p.id).unwrap();
    assert_eq!(revs.iter().map(|r| (r.number, r.is_open)).collect::<Vec<_>>(), [(1, true)]);
    // Net change: created in this revision.
    let lines: Vec<&str> = revs[0].changes.iter().map(|c| c.summary.as_str()).collect();
    assert_eq!(lines, ["MERC-1 criado: A", "MERC-2 criado: B"]);
}

#[test]
fn turn_of_the_day_closes_the_revision_with_changes() {
    let (g, now) = env_with_clock();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    g.items().set_status(a.item_id, ItemStatus::Approved).unwrap();
    let last_change = g.items().events(a.item_id).unwrap().last().unwrap().at.clone();
    advance_days(&now, 1);
    let v = g.items().set_status(a.item_id, ItemStatus::InProgress).unwrap().unwrap();
    assert_eq!(v.rev_start, 2);
    let first = g.items().revision(p.id, 1).unwrap().unwrap();
    assert_eq!(
        (first.is_open, first.summary.as_str(), first.created_at.as_str()),
        (false, "Alterações de 10/03/2026", last_change.as_str())
    );
    assert!(g.items().revision(p.id, 2).unwrap().unwrap().is_open);
    // The list of the closed day stays as it was.
    assert_eq!(g.items().list_items(p.id, Some(1), Archived::Any).unwrap()[0].data.status, ItemStatus::Approved);
}

#[test]
fn turn_of_the_day_with_an_empty_revision_restarts_the_timer() {
    let (g, now) = env_with_clock();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    cut(&g, p.id);
    let opened = g.items().open_revision(p.id, "").unwrap(); // empty
    advance_days(&now, 2);
    g.items().set_status(a.item_id, ItemStatus::Approved).unwrap();
    let revs = g.items().revisions(p.id).unwrap();
    assert_eq!(revs.iter().map(|r| (r.number, r.is_open)).collect::<Vec<_>>(), [(2, true), (1, false)]);
    assert!(revs[0].created_at > opened.created_at); // restarted, not closed
    assert!(revs[0].created_at.starts_with("2026-03-12"), "{}", revs[0].created_at);
}

#[test]
fn roll_day_on_loading_a_project() {
    let (g, now) = env_with_clock();
    let p = project(&g);
    g.items().create(p.id, &make("A"), None).unwrap();
    assert!(!g.items().day_turned(p.id).unwrap());
    assert!(!g.items().roll_day(p.id).unwrap()); // same day
    advance_days(&now, 1);
    assert!(g.items().day_turned(p.id).unwrap());
    assert!(g.items().roll_day(p.id).unwrap());
    assert!(g.items().get_open_revision(p.id).unwrap().is_none());
    assert!(g.items().revision(p.id, 1).unwrap().unwrap().summary.starts_with("Alterações de "));
    // An empty open revision only restarts.
    g.items().open_revision(p.id, "").unwrap();
    advance_days(&now, 1);
    assert!(!g.items().roll_day(p.id).unwrap());
    assert_eq!(g.items().get_open_revision(p.id).unwrap().unwrap().number, 2);
}

#[test]
fn events_record_what_happened() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    g.items().set_status(a.item_id, ItemStatus::InProgress).unwrap();
    let data = g.items().get(a.item_id, None).unwrap().unwrap().data;
    g.items().update(a.item_id, &giano_core::domain::ItemData { title: s("A2"), ..data }).unwrap();
    let data = g.items().get(a.item_id, None).unwrap().unwrap().data;
    g.items().update(a.item_id, &giano_core::domain::ItemData { body: s("corpo"), ..data }).unwrap(); // same revision
    g.items().set_status(a.item_id, ItemStatus::Open).unwrap();
    g.items().archive(a.item_id).unwrap();
    g.items().unarchive(a.item_id).unwrap();
    let events: Vec<_> = g
        .items()
        .events(a.item_id)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.from_status, e.to_status, e.source, e.revision))
        .collect();
    let m = s("manual");
    assert_eq!(
        events,
        [
            (s("created"), None, Some(s("open")), m.clone(), 1),
            (s("status"), Some(s("open")), Some(s("in_progress")), m.clone(), 1),
            (s("edited"), None, None, m.clone(), 1), // once per revision
            (s("status"), Some(s("in_progress")), Some(s("open")), m.clone(), 1),
            (s("archived"), None, None, m.clone(), 1),
            (s("restored"), None, None, m, 1),
        ]
    );
}

#[test]
fn events_survive_going_back_to_what_it_was() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    cut(&g, p.id);
    g.items().set_status(a.item_id, ItemStatus::Approved).unwrap();
    g.items().set_status(a.item_id, ItemStatus::Open).unwrap(); // back: the item leaves the revision
    assert!(g.items().get_open_revision(p.id).unwrap().unwrap().changes.is_empty());
    let events: Vec<_> =
        g.items().events(a.item_id).unwrap().into_iter().map(|e| (e.kind, e.to_status, e.revision)).collect();
    assert_eq!(
        events,
        [(s("created"), Some(s("open")), 1), (s("status"), Some(s("approved")), 2), (s("status"), Some(s("open")), 2)]
    );
}

#[test]
fn html_export_is_a_milestone() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    let opts = HtmlOptions { mark_in_progress: true, ..Default::default() };
    let r = g.exports().export_html("MERC", &opts, None).unwrap();
    let rev = g.items().revision(p.id, 1).unwrap().unwrap();
    assert_eq!((rev.is_open, rev.summary.as_str()), (false, "Exportação HTML"));
    assert!(r.path.file_name().unwrap().to_string_lossy().starts_with("giano_MERC_rev1_"));
    assert_eq!(g.items().get(a.item_id, None).unwrap().unwrap().data.status, ItemStatus::InProgress);
    assert_eq!(g.items().events(a.item_id).unwrap().last().unwrap().source, "export");
    // Nothing changed since: the export uses the last closed revision, nothing is created.
    let r = g.exports().export_html("MERC", &opts, None).unwrap();
    assert!(r.path.file_name().unwrap().to_string_lossy().starts_with("giano_MERC_rev1_"));
    assert_eq!(g.items().latest_revision(p.id).unwrap(), 1);
}

#[test]
fn claude_export_is_a_milestone() {
    let g = env();
    let p = project(&g);
    g.items().create(p.id, &make("A"), None).unwrap();
    let r = g.exports().export_claude("MERC", &ClaudeOptions::default()).unwrap();
    assert!(r.content.contains("lista na Rev. 1"), "{}", r.content);
    assert_eq!(g.items().revision(p.id, 1).unwrap().unwrap().summary, "Exportação Claude");
    g.items().open_revision(p.id, "").unwrap(); // empty: dropped by the next export
    g.exports().export_claude("MERC", &ClaudeOptions::default()).unwrap();
    assert_eq!(g.items().latest_revision(p.id).unwrap(), 1);
    assert!(g.items().get_open_revision(p.id).unwrap().is_none());
}

#[test]
fn close_for_a_new_version() {
    let g = env();
    let p = project(&g);
    g.items().create(p.id, &make("A"), None).unwrap();
    assert_eq!(g.items().close_for(p.id, "Versão 1.0.0").unwrap(), 1);
    assert_eq!(g.items().revision(p.id, 1).unwrap().unwrap().summary, "Versão 1.0.0");
    assert_eq!(g.items().close_for(p.id, "Versão 1.0.1").unwrap(), 1); // nothing new
    assert_eq!(g.items().revision(p.id, 1).unwrap().unwrap().summary, "Versão 1.0.0");
}

#[test]
fn open_revision_returns_the_open_one() {
    let g = env();
    let p = project(&g);
    g.items().create(p.id, &make("A"), None).unwrap();
    // Opened by the change, no summary while open; asking to open it gives it a summary.
    let rev = g.items().open_revision(p.id, "Sprint").unwrap();
    assert_eq!((rev.number, rev.summary.as_str(), rev.is_open), (1, "Sprint", true));
    // A summary already given is kept.
    assert_eq!(g.items().open_revision(p.id, "Outro").unwrap().summary, "Sprint");
}

#[test]
fn mcp_changes_are_recorded_as_chat() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    let mut server = Server::new(&g.g, p.id, None);
    let r = server.call("mudar_status", &json!({"codigos": ["MERC-1"], "status": "aprovado"}));
    assert_eq!(r["isError"], false, "{r}");
    let events: Vec<_> = g.items().events(a.item_id).unwrap().into_iter().map(|e| (e.kind, e.source)).collect();
    assert_eq!(events, [(s("created"), s("manual")), (s("status"), s("chat"))]);
    // Into the open revision of the day, like any other change.
    assert_eq!(g.items().revisions(p.id).unwrap().len(), 1);
}
