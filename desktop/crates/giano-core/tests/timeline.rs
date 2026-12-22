//! Timeline of an item (GIANO-12): its events (GIANO-23), revisions and linked PRs.

mod common;

use common::*;
use giano_core::domain::{ItemStatus, TimelineKind};
use giano_core::params;

#[test]
fn timeline_lists_each_step_with_its_time_and_source() {
    let g = env();
    let p = project(&g);
    let items = g.items();
    let a = items.create(p.id, &make("A").tags(&["ux"]), None).unwrap();
    let other = items.create(p.id, &make("B"), None).unwrap();
    items.set_status(a.item_id, ItemStatus::InProgress).unwrap();
    items.set_status(other.item_id, ItemStatus::Approved).unwrap();
    items.update(a.item_id, &make("A2").tags(&["ux", "api"]).status(ItemStatus::InProgress)).unwrap();
    items.update(a.item_id, &make("A3").tags(&["ux", "api"]).status(ItemStatus::InProgress)).unwrap();
    items.archive(a.item_id).unwrap();
    items.unarchive(a.item_id).unwrap();

    // Everything in the open revision of the day: one entry per step (B's steps are not there),
    // "Editado" once per revision.
    let t = items.timeline(a.item_id).unwrap();
    let kinds: Vec<TimelineKind> = t.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [TimelineKind::Created, TimelineKind::Changed, TimelineKind::Changed, TimelineKind::Archived, TimelineKind::Restored]
    );
    assert!(t.iter().all(|e| e.revision == Some(1) && e.revision_open && e.source.is_none()));
    assert_eq!(t[0].events, ["Criado", "Status Aberto"]);
    assert_eq!(t[1].events, ["Status Aberto → Em desenvolvimento"]);
    assert_eq!(t[2].events, ["Editado"]);
    assert_eq!(t[3].events, ["Arquivado"]);
    assert!(t[3].archived);
    assert_eq!(t[4].events, ["Restaurado"]);
    assert!(!t[4].archived);
    let ats: Vec<&str> = t.iter().map(|e| e.at.as_str()).collect();
    assert!(ats.windows(2).all(|w| w[0] < w[1]), "{ats:?}"); // each step at its own time

    // A step undone in the same revision is still there (the events record what happened).
    items.set_status(a.item_id, ItemStatus::Approved).unwrap();
    items.set_status(a.item_id, ItemStatus::InProgress).unwrap();
    let t = items.timeline(a.item_id).unwrap();
    assert_eq!(t.len(), 7);
    assert_eq!(t[6].events, ["Status Aprovado → Em desenvolvimento"]);
}

#[test]
fn revisions_without_events_keep_the_version_entries() {
    // Items from before GIANO-23 have no events: their revisions come from the versions.
    let g = env();
    let p = project(&g);
    let items = g.items();
    let a = items.create(p.id, &make("A"), None).unwrap();
    cut(&g, p.id);
    items.set_status(a.item_id, ItemStatus::InProgress).unwrap();
    cut(&g, p.id);
    g.db().execute("DELETE FROM item_events", params![]).unwrap();
    let t = items.timeline(a.item_id).unwrap();
    let revs: Vec<i64> = t.iter().map(|e| e.revision.unwrap()).collect();
    assert_eq!(revs, [1, 2]);
    assert_eq!(t[1].events, ["Status Aberto → Em desenvolvimento"]);
    assert_eq!(t[1].revision_title, "MERC-1: status Aberto → Em desenvolvimento");
    let rev2 = items.revision(p.id, 2).unwrap().unwrap();
    assert_eq!(t[1].at, rev2.created_at);
}

#[test]
fn timeline_of_addendum_prs_sources_and_deleted() {
    let g = env();
    let p = project(&g);
    let items = g.items();
    let a = items.create(p.id, &make("A"), None).unwrap();
    let add = items.create_addendum(a.item_id, &make("A.1"), None).unwrap();
    assert_eq!(items.timeline(add.item_id).unwrap()[0].events, ["Criado (adendo de MERC-1)", "Status Aberto"]);

    // A linked PR comes in by its date, without revision; the status change it makes is an
    // event "pelo PR".
    let b = items.create(p.id, &make("B"), None).unwrap();
    items.link_pr(&[b.item_id], "https://github.com/o/r/pull/7", true).unwrap();
    let t = items.timeline(b.item_id).unwrap();
    let pr = t.iter().find(|e| e.kind == TimelineKind::Pr).unwrap();
    assert_eq!(pr.revision, None);
    assert_eq!(pr.events, ["PR vinculado: o/r#7"]);
    assert_eq!(pr.url.as_deref(), Some("https://github.com/o/r/pull/7"));
    let step = t.iter().find(|e| e.kind == TimelineKind::Changed).unwrap();
    assert_eq!(step.events, ["Status Aberto → Desenvolvido"]);
    assert_eq!(step.source.as_deref(), Some("pelo PR"));

    let c = items.create(p.id, &make("C"), None).unwrap();
    cut(&g, p.id);
    let rev = items.delete(c.item_id).unwrap();
    let t = items.timeline(c.item_id).unwrap();
    assert_eq!(t.last().unwrap().kind, TimelineKind::Deleted);
    assert_eq!(t.last().unwrap().revision, Some(rev));
}
