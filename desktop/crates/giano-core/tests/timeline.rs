//! Timeline of an item (GIANO-12): its revisions and linked PRs.

mod common;

use common::*;
use giano_core::domain::{ItemStatus, TimelineKind};

#[test]
fn timeline_lists_each_revision_with_what_changed() {
    let g = env();
    let p = project(&g);
    let items = g.items();
    let a = items.create(p.id, &make("A").tags(&["ux"]), None).unwrap();
    let other = items.create(p.id, &make("B"), None).unwrap();
    items.set_status(a.item_id, ItemStatus::InProgress).unwrap();
    items.set_status(other.item_id, ItemStatus::Approved).unwrap();
    items.update(a.item_id, &make("A2").tags(&["ux", "api"]).status(ItemStatus::InProgress)).unwrap();
    items.archive(a.item_id).unwrap();
    items.unarchive(a.item_id).unwrap();

    let t = items.timeline(a.item_id).unwrap();
    let kinds: Vec<TimelineKind> = t.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [TimelineKind::Created, TimelineKind::Changed, TimelineKind::Changed, TimelineKind::Archived, TimelineKind::Restored]
    );
    // Only the revisions where A has a new version (B's revisions are not there).
    let revs: Vec<i64> = t.iter().map(|e| e.revision.unwrap()).collect();
    assert_eq!(revs, [1, 3, 5, 6, 7]);
    assert_eq!(t[0].events, ["Criado", "Status Aberto"]);
    assert_eq!(t[1].events, ["Status Aberto → Em desenvolvimento"]);
    assert_eq!(t[1].revision_title, "MERC-1: status Aberto → Em desenvolvimento");
    assert_eq!(t[2].events, ["Título \"A\" → \"A2\"", "Tags +api"]);
    assert_eq!(t[3].events, ["Arquivado"]);
    assert!(t[3].archived);
    assert_eq!(t[4].events, ["Restaurado"]);
    assert!(!t[4].archived);
    let rev3 = items.revision(p.id, 3).unwrap().unwrap();
    assert_eq!(t[1].at, rev3.created_at);
}

#[test]
fn timeline_of_addendum_block_deleted_and_prs() {
    let g = env();
    let p = project(&g);
    let items = g.items();
    let a = items.create(p.id, &make("A"), None).unwrap();
    let add = items.create_addendum(a.item_id, &make("A.1"), None).unwrap();
    assert_eq!(items.timeline(add.item_id).unwrap()[0].events, ["Criado (adendo de MERC-1)", "Status Aberto"]);

    // A block (open revision): the item appears once, with its net change and the block's
    // summary; the revision is open until closed.
    let b = items.create(p.id, &make("B"), None).unwrap();
    items.open_revision(p.id, "Bloco").unwrap();
    items.set_status(b.item_id, ItemStatus::Approved).unwrap();
    items.set_status(b.item_id, ItemStatus::InProgress).unwrap();
    let t = items.timeline(b.item_id).unwrap();
    assert_eq!(t.len(), 2);
    assert!(t[1].revision_open);
    assert_eq!(t[1].revision_title, "Bloco");
    assert_eq!(t[1].events, ["Status Aberto → Em desenvolvimento"]);
    items.close_revision(p.id, None).unwrap();

    // A linked PR comes in by its date, without revision (the status change it makes does).
    items.link_pr(&[b.item_id], "https://github.com/o/r/pull/7", true).unwrap();
    let t = items.timeline(b.item_id).unwrap();
    let last = &t[t.len() - 2..];
    let kinds: Vec<TimelineKind> = last.iter().map(|e| e.kind).collect();
    assert!(kinds.contains(&TimelineKind::Pr) && kinds.contains(&TimelineKind::Changed));
    let pr = last.iter().find(|e| e.kind == TimelineKind::Pr).unwrap();
    assert_eq!(pr.revision, None);
    assert_eq!(pr.events, ["PR vinculado: o/r#7"]);
    assert_eq!(pr.url.as_deref(), Some("https://github.com/o/r/pull/7"));

    let c = items.create(p.id, &make("C"), None).unwrap();
    let rev = items.delete(c.item_id).unwrap();
    let t = items.timeline(c.item_id).unwrap();
    assert_eq!(t.last().unwrap().kind, TimelineKind::Deleted);
    assert_eq!(t.last().unwrap().revision, Some(rev));
}
