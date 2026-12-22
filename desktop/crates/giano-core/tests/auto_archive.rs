//! Automatic archiving of done items after the project's deadline (GIANO-4).

mod common;

use std::sync::{Arc, Mutex};

use chrono::{Duration, NaiveDate, NaiveDateTime};
use common::*;
use giano_core::config::DbTarget;
use giano_core::domain::{auto_archive_label, ItemData, ItemStatus, ItemView, Project};
use giano_core::services::items::Archived;
use giano_core::Giano;

/// A clock the test moves by hand (`advance`).
struct Clock(Arc<Mutex<NaiveDateTime>>);

impl Clock {
    fn advance(&self, days: i64) {
        *self.0.lock().unwrap() += Duration::days(days);
    }
}

fn setup() -> (tempfile::TempDir, Giano, Clock) {
    let dir = tempfile::tempdir().unwrap();
    let start = NaiveDate::from_ymd_opt(2026, 3, 10).unwrap().and_hms_opt(9, 0, 0).unwrap();
    let now = Arc::new(Mutex::new(start));
    let shared = now.clone();
    let clock: giano_core::Clock = Arc::new(move || *shared.lock().unwrap());
    let g = Giano::open(Some(&DbTarget::local(dir.path().join("test.db"))), clock).unwrap();
    (dir, g, Clock(now))
}

fn codes(views: &[ItemView]) -> Vec<String> {
    views.iter().map(ItemView::code).collect()
}

fn with_days(g: &Giano, p: &Project, days: Option<i64>) -> Project {
    g.projects().set_auto_archive_days(p.id, days).unwrap()
}

#[test]
fn off_by_default_archives_nothing() {
    let (_d, g, clock) = setup();
    let p = project(&g);
    assert_eq!(p.auto_archive_days, None);
    g.items().create(p.id, &make("Feito").status(ItemStatus::Done), None).unwrap();
    clock.advance(400);
    let before = g.items().latest_revision(p.id).unwrap();
    assert!(g.items().auto_archive(&p).unwrap().is_empty());
    assert_eq!(g.items().latest_revision(p.id).unwrap(), before);
}

#[test]
fn archives_items_done_longer_than_the_deadline_in_one_revision() {
    let (_d, g, clock) = setup();
    let p = project(&g);
    let items = g.items();
    let old1 = items.create(p.id, &make("Velho 1"), None).unwrap();
    let old2 = items.create(p.id, &make("Velho 2").status(ItemStatus::Done), None).unwrap();
    let discarded = items.create(p.id, &make("Descartado").status(ItemStatus::Discarded), None).unwrap();
    let developed = items.create(p.id, &make("Desenvolvido").status(ItemStatus::Developed), None).unwrap();
    let addendum = items.create_addendum(old1.item_id, &make("Adendo").status(ItemStatus::Done), None).unwrap();
    clock.advance(2);
    items.set_status(old1.item_id, ItemStatus::Done).unwrap();
    clock.advance(10);
    let recent = items.create(p.id, &make("Recente").status(ItemStatus::Done), None).unwrap();
    // Editing the text of a done item does not restart the count.
    items.update(old2.item_id, &ItemData { body: "texto novo".into(), ..old2.data.clone() }).unwrap();
    clock.advance(20); // old1: 30 days, old2 / addendum: 32, recent: 20

    let p = with_days(&g, &p, Some(30));
    let before = items.latest_revision(p.id).unwrap();
    let archived = items.auto_archive(&p).unwrap();
    // Exactly 30 days is not "more than" the deadline.
    assert_eq!(codes(&archived), ["MERC-1.1", "MERC-2"]);
    assert!(archived.iter().all(|v| v.data.archived));
    assert_eq!(items.latest_revision(p.id).unwrap(), before + 1);
    // GIANO-23: into the open revision of the day; the events say it was automatic.
    let rev = items.revision(p.id, before + 1).unwrap().unwrap();
    assert!(rev.is_open);
    assert_eq!(items.events(old2.item_id).unwrap().last().unwrap().source, "auto_archive");
    assert_eq!(addendum.code(), "MERC-1.1");

    clock.advance(1);
    let archived = items.auto_archive(&p).unwrap();
    assert_eq!(codes(&archived), ["MERC-1"]);
    let normal = codes(&items.list_items(p.id, None, Archived::No).unwrap());
    assert_eq!(normal, ["MERC-3", "MERC-4", "MERC-5"]);
    let _ = (discarded, developed, recent);

    // Nothing more to do: no revision.
    let before = items.latest_revision(p.id).unwrap();
    assert!(items.auto_archive(&p).unwrap().is_empty());
    assert_eq!(items.latest_revision(p.id).unwrap(), before);
}

#[test]
fn counts_from_the_last_time_it_became_done_or_was_restored() {
    let (_d, g, clock) = setup();
    let p = with_days(&g, &project(&g), Some(7));
    let items = g.items();
    let v = items.create(p.id, &make("Vai e volta").status(ItemStatus::Done), None).unwrap();
    clock.advance(5);
    items.set_status(v.item_id, ItemStatus::InProgress).unwrap();
    items.set_status(v.item_id, ItemStatus::Done).unwrap();
    clock.advance(5); // 10 days since created, 5 since done again
    assert!(items.auto_archive(&p).unwrap().is_empty());
    clock.advance(3);
    assert_eq!(codes(&items.auto_archive(&p).unwrap()), ["MERC-1"]);

    // Restored by the user: the count starts again.
    items.unarchive(v.item_id).unwrap();
    clock.advance(3);
    assert!(items.auto_archive(&p).unwrap().is_empty());
    clock.advance(5);
    assert_eq!(codes(&items.auto_archive(&p).unwrap()), ["MERC-1"]);
}

#[test]
fn goes_into_the_open_revision_and_skips_archived_projects() {
    let (_d, g, clock) = setup();
    let p = with_days(&g, &project(&g), Some(15));
    let items = g.items();
    items.create(p.id, &make("A").status(ItemStatus::Done), None).unwrap();
    items.create(p.id, &make("B").status(ItemStatus::Done), None).unwrap();
    clock.advance(16);
    let open = items.open_revision(p.id, "Minha revisão").unwrap();
    assert_eq!(items.auto_archive(&p).unwrap().len(), 2);
    assert_eq!(items.latest_revision(p.id).unwrap(), open.number);
    assert_eq!(items.revision(p.id, open.number).unwrap().unwrap().changes.len(), 2);
    items.close_revision(p.id, None).unwrap();

    let q = g.projects().create("RH", "RH", "").unwrap();
    let q = with_days(&g, &q, Some(7));
    items.create(q.id, &make("C").status(ItemStatus::Done), None).unwrap();
    clock.advance(30);
    let q = g.projects().set_active(q.id, false).unwrap();
    assert!(items.auto_archive(&q).unwrap().is_empty());
}

#[test]
fn deadline_options_are_validated() {
    let (_d, g, _clock) = setup();
    let p = project(&g);
    for days in [Some(7), Some(15), Some(30), Some(90), Some(180), None] {
        assert_eq!(with_days(&g, &p, days).auto_archive_days, days);
    }
    assert!(g.projects().set_auto_archive_days(p.id, Some(10)).is_err());
    assert_eq!(auto_archive_label(Some(90)), "3 meses");
    assert_eq!(auto_archive_label(None), "Desativado");
}

#[test]
fn archives_groups_whose_items_are_all_archived() {
    use giano_core::services::groups::NewGroup;
    let (_d, g, clock) = setup();
    let p = project(&g);
    let items = g.items();
    let done = |t: &str| items.create(p.id, &make(t).status(ItemStatus::Done), None).unwrap();
    let (a, b, c) = (done("A"), done("B"), done("C"));
    let d = items.create(p.id, &make("D"), None).unwrap();
    let new = |n: &str| NewGroup { name: n.into(), ..Default::default() };
    let ready = g.groups().create(p.id, &new("Pronto"), &[a.item_id, b.item_id], false).unwrap().group;
    let mixed = g.groups().create(p.id, &new("Misto"), &[c.item_id, d.item_id], false).unwrap().group;
    clock.advance(40);
    let p = with_days(&g, &p, Some(30));

    let r = items.auto_archive_all(&p).unwrap();
    assert_eq!(codes(&r.items), ["MERC-1", "MERC-2", "MERC-3"]);
    assert_eq!(r.groups.iter().map(|x| x.code.as_str()).collect::<Vec<_>>(), ["G1"]);
    assert!(g.groups().require(ready.id).unwrap().archived);
    assert!(!g.groups().require(mixed.id).unwrap().archived);

    // A group restored by hand stays restored.
    g.groups().set_archived(ready.id, false).unwrap();
    assert!(items.auto_archive_all(&p).unwrap().groups.is_empty());
    assert!(!g.groups().require(ready.id).unwrap().archived);
}
