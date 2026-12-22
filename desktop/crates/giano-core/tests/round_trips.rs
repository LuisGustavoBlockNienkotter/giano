//! Round trips per write (GIANO-15.1). On Turso each one is an HTTP request (~40 ms), so the
//! number must not grow with the number of items. `Database::round_trips` counts them the
//! same way on a local file (deferred statements are free, as on Turso).

mod common;

use common::*;
use giano_core::domain::ItemStatus;

fn trips(g: &giano_core::Giano, f: impl FnOnce()) -> u64 {
    let before = g.db().round_trips();
    f();
    g.db().round_trips() - before
}

#[test]
fn single_item_writes() {
    let g = env();
    let p = project(&g);
    let mut id = 0;
    let mut b = 0;
    // project, latest revision, item (RETURNING its number), version, COMMIT; the open
    // revision (GIANO-23), the line and the event are deferred
    assert_eq!(trips(&g, || id = g.items().create(p.id, &make("A").tags(&["x", "y"]), None).unwrap().item_id), 5);
    // Into the open revision: the same
    assert_eq!(trips(&g, || b = g.items().create(p.id, &make("B"), None).unwrap().item_id), 5);
    cut(&g, p.id);
    // item + latest revision in one query, version, COMMIT (the first change after a
    // milestone opens the revision, deferred with the version)
    assert_eq!(trips(&g, || drop(g.items().update(id, &make("A2").tags(&["y", "z"])).unwrap())), 3);
    // The open revision exists now: the same
    assert_eq!(trips(&g, || drop(g.items().set_status(b, ItemStatus::Approved).unwrap())), 3);
    // Changed again in the same revision: + the version before (the version is rewritten)
    assert_eq!(trips(&g, || drop(g.items().set_status(id, ItemStatus::Approved).unwrap())), 4);
    // No real change: the read only (and the COMMIT of the empty transaction).
    assert_eq!(trips(&g, || drop(g.items().set_status(b, ItemStatus::Approved).unwrap())), 2);
    cut(&g, p.id);
    assert_eq!(trips(&g, || drop(g.items().archive(id).unwrap())), 3);
    cut(&g, p.id);
    assert_eq!(trips(&g, || drop(g.items().unarchive(id).unwrap())), 3);
    cut(&g, p.id);
    assert_eq!(trips(&g, || drop(g.items().create_addendum(id, &make("A.1"), None).unwrap())), 4);
}

#[test]
fn batches_do_not_grow_with_the_items() {
    let g = env();
    let p = project(&g);
    let ids: Vec<i64> = (0..10).map(|i| g.items().create(p.id, &make(&format!("Item {i}")).tags(&["t"]), None).unwrap().item_id).collect();
    cut(&g, p.id);
    // items, latest revision, versions, COMMIT (the first one opens the revision, deferred)
    assert_eq!(trips(&g, || assert_eq!(g.items().set_status_many(&ids[..2], ItemStatus::Analysis, None).unwrap().len(), 2)), 4);
    assert_eq!(trips(&g, || assert_eq!(g.items().set_status_many(&ids[2..], ItemStatus::Analysis, None).unwrap().len(), 8)), 4);
    // Changed again in the same open revision (rewritten): + the versions before, for all
    assert_eq!(trips(&g, || assert_eq!(g.items().set_status_many(&ids[..2], ItemStatus::Approved, None).unwrap().len(), 2)), 5);
    assert_eq!(trips(&g, || assert_eq!(g.items().set_status_many(&ids[2..], ItemStatus::Approved, None).unwrap().len(), 8)), 5);
    cut(&g, p.id);
    // + project
    assert_eq!(trips(&g, || assert_eq!(g.items().set_archived_many(&ids[..2], true, None).unwrap().len(), 2)), 5);
    assert_eq!(trips(&g, || assert_eq!(g.items().set_archived_many(&ids[2..], true, None).unwrap().len(), 8)), 5);
    cut(&g, p.id);
    assert_eq!(trips(&g, || assert_eq!(g.items().set_archived_many(&ids, false, None).unwrap().len(), 10)), 5);
    cut(&g, p.id);
    // items, project, links already there, latest revision, versions, COMMIT
    let url = "https://github.com/o/r/pull/1";
    assert_eq!(trips(&g, || assert_eq!(g.items().link_pr(&ids[..2], url, true).unwrap().changed.len(), 2)), 6);
    let url = "https://github.com/o/r/pull/2";
    assert_eq!(trips(&g, || assert_eq!(g.items().link_pr(&ids[2..], url, true).unwrap().changed.len(), 8)), 6);
}

#[test]
fn collecting_revision_reads_the_version_before_once() {
    let g = env();
    let p = project(&g);
    let ids: Vec<i64> = (0..5).map(|i| g.items().create(p.id, &make(&format!("Item {i}")), None).unwrap().item_id).collect();
    cut(&g, p.id);
    g.items().open_revision(p.id, "bloco").unwrap();
    g.items().set_status_many(&ids, ItemStatus::Analysis, None).unwrap();
    // Changed again in the open revision: + one query for the versions before, for all.
    assert_eq!(trips(&g, || drop(g.items().set_status_many(&ids, ItemStatus::Approved, None).unwrap())), 5);
    // Back to what it was: no new version (read, version before, COMMIT).
    assert_eq!(trips(&g, || drop(g.items().set_status(ids[0], ItemStatus::Open).unwrap())), 3);
    let rev = g.items().close_revision(p.id, None).unwrap().unwrap();
    assert_eq!(rev.changes.len(), 4); // ids[0] went back to what it was
}

/// What the app adds to a write to patch its list in place (GIANO-15.3): one query each.
#[test]
fn patch_queries() {
    let g = env();
    let p = project(&g);
    let a = g.items().create(p.id, &make("A"), None).unwrap();
    let b = g.items().create(p.id, &make("B"), None).unwrap();
    g.items().link_pr(&[a.item_id], "https://github.com/o/r/pull/1", false).unwrap();
    cut(&g, p.id);
    g.items().open_revision(p.id, "bloco").unwrap();
    g.items().set_status(b.item_id, ItemStatus::Approved).unwrap();
    let mut latest = None;
    assert_eq!(trips(&g, || latest = g.items().latest_revision_full(p.id).unwrap()), 1);
    let latest = latest.unwrap();
    assert!(latest.is_open);
    assert_eq!(latest.changes.len(), 1);
    let mut prs = Default::default();
    assert_eq!(trips(&g, || prs = g.items().prs_of(&[a.item_id, b.item_id]).unwrap()), 1);
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[&a.item_id][0].url, "https://github.com/o/r/pull/1");
    let (rev, deleted) = g.items().delete_view(b.item_id).unwrap();
    assert_eq!((rev, deleted.item_id), (latest.number, b.item_id));
}
