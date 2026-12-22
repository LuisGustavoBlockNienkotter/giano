//! Pull requests linked to items and the status "Desenvolvido" (V8).

mod common;

use common::*;
use giano_core::db::Database;
use giano_core::domain::{parse_choice, Choice, ItemStatus};
use giano_core::params;

const PR: &str = "https://github.com/acme/loja/pull/12";

#[test]
fn developed_status() {
    assert_eq!(parse_choice::<ItemStatus>("desenvolvido").unwrap(), ItemStatus::Developed);
    assert_eq!(parse_choice::<ItemStatus>("Em desenvolvimento").unwrap(), ItemStatus::InProgress);
    let all = ItemStatus::ALL;
    let pos = |s| all.iter().position(|x| *x == s).unwrap();
    assert!(pos(ItemStatus::InProgress) < pos(ItemStatus::Developed) && pos(ItemStatus::Developed) < pos(ItemStatus::Done));
    let e = env();
    let p = project(&e);
    let v = e.items().create(p.id, &make("A").status(ItemStatus::Developed), None).unwrap();
    assert_eq!(e.items().get(v.item_id, None).unwrap().unwrap().data.status, ItemStatus::Developed);
}

#[test]
fn link_pr_moves_to_developed_in_one_revision() {
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A").status(ItemStatus::InProgress), None).unwrap();
    let b = e.items().create(p.id, &make("B"), None).unwrap();
    let c = e.items().create(p.id, &make("C").status(ItemStatus::Done), None).unwrap();
    cut(&e, p.id);
    let before = e.items().latest_revision(p.id).unwrap();

    let r = e.items().link_pr(&[a.item_id, b.item_id, c.item_id, a.item_id], &format!("{PR}/files"), true).unwrap();
    let codes = |v: &[giano_core::domain::ItemView]| v.iter().map(|x| x.code()).collect::<Vec<_>>();
    assert_eq!(codes(&r.linked), ["MERC-1", "MERC-2", "MERC-3"]);
    assert_eq!(codes(&r.changed), ["MERC-1", "MERC-2"]);
    assert!(r.changed.iter().all(|v| v.data.status == ItemStatus::Developed));
    assert_eq!(r.label, "acme/loja#12");
    assert_eq!(e.items().get(c.item_id, None).unwrap().unwrap().data.status, ItemStatus::Done);
    assert_eq!(e.items().latest_revision(p.id).unwrap(), before + 1);
    let rev = &e.items().revisions(p.id).unwrap()[0];
    assert!(rev.is_open && rev.changes.len() == 2); // into the open revision (GIANO-23)
    let events: Vec<_> = e.items().events(b.item_id).unwrap().into_iter().map(|x| (x.kind, x.source)).collect();
    assert_eq!(events, [("created".to_string(), "manual".to_string()), ("status".to_string(), "pr".to_string())]);
    assert_eq!(e.items().prs(a.item_id).unwrap().iter().map(|x| x.url.as_str()).collect::<Vec<_>>(), [PR]);
    assert_eq!(e.items().prs_by_item(p.id).unwrap().len(), 3);

    let again = e.items().link_pr(&[a.item_id], PR, true).unwrap();
    assert!(again.linked.is_empty() && again.changed.is_empty());
    assert_eq!(codes(&again.already), ["MERC-1"]);
    assert_eq!(e.items().latest_revision(p.id).unwrap(), before + 1);

    e.items().unlink_pr(a.item_id, &format!("{PR}/")).unwrap();
    assert!(e.items().prs(a.item_id).unwrap().is_empty());
    assert_eq!(e.items().get(a.item_id, None).unwrap().unwrap().data.status, ItemStatus::Developed);
    assert_eq!(e.items().latest_revision(p.id).unwrap(), before + 1);
    assert!(e.items().unlink_pr(a.item_id, PR).unwrap_err().to_string().contains("não está vinculado"));
}

#[test]
fn link_pr_keep_status_open_revision_and_refusals() {
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A"), None).unwrap();
    let r = e.items().link_pr(&[a.item_id], PR, false).unwrap();
    assert!(r.changed.is_empty());
    assert_eq!(e.items().get(a.item_id, None).unwrap().unwrap().data.status, ItemStatus::Open);

    let b = e.items().create(p.id, &make("B"), None).unwrap();
    e.items().archive(b.item_id).unwrap();
    let err = e.items().link_pr(&[a.item_id, b.item_id], "https://github.com/acme/loja/pull/13", true).unwrap_err();
    assert!(err.to_string().contains("arquivado"), "{err}");
    assert_eq!(e.items().prs(a.item_id).unwrap().len(), 1); // all or nothing
    assert!(e.items().link_pr(&[], PR, true).is_err());
    assert!(e.items().link_pr(&[a.item_id], "nada", true).is_err());

    let rev = e.items().open_revision(p.id, "Sprint").unwrap();
    e.items().link_pr(&[a.item_id], "https://github.com/acme/loja/pull/14", true).unwrap();
    assert_eq!(e.items().get(a.item_id, None).unwrap().unwrap().rev_start, rev.number);
    assert_eq!(e.items().get_open_revision(p.id).unwrap().unwrap().number, rev.number);
}

#[test]
fn v8_keeps_versions_tags_and_search() {
    use giano_core::db::migrations::MIGRATIONS;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v7.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL)").unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version <= 7) {
            conn.execute_batch(m.sql).unwrap();
            conn.execute("INSERT INTO schema_version VALUES (?1)", [m.version]).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO projects (id, code, name, created_at) VALUES (1, 'MERC', 'M', '2026-01-01');
             INSERT INTO revisions (project_id, number, created_at, summary) VALUES (1, 1, '2026-01-01', 'x');
             INSERT INTO items (id, project_id, number, created_at) VALUES (1, 1, 1, '2026-01-01');
             INSERT INTO item_versions (id, item_id, rev_start, title, type, priority, difficulty, status, archived)
                 VALUES (40, 1, 1, 'Login', 'improvement', 'high', 2, 'in_progress', 0);
             INSERT INTO tags (id, name) VALUES (1, 'sso');
             INSERT INTO item_version_tags VALUES (40, 1);
             INSERT INTO item_fts (rowid, title, body, tags) VALUES (40, 'Login', '', 'sso');",
        )
        .unwrap();
    }
    let db = Database::open_local(&path).unwrap();
    let v: i64 = db.query_one("SELECT MAX(version) FROM schema_version", params![]).unwrap().unwrap().at(0);
    assert_eq!(v, MIGRATIONS.len() as i64);
    let row = db.query_one("SELECT id, status FROM item_versions", params![]).unwrap().unwrap();
    assert_eq!((row.get::<i64>("id"), row.get::<String>("status")), (40, "in_progress".to_string()));
    let tag: i64 = db.query_one("SELECT version_id FROM item_version_tags", params![]).unwrap().unwrap().at(0);
    assert_eq!(tag, 40);
    db.execute("UPDATE item_versions SET status = 'developed' WHERE id = 40", params![]).unwrap();
    assert!(db.execute("UPDATE item_versions SET status = 'bogus' WHERE id = 40", params![]).is_err());
    assert!(db
        .execute(
            "INSERT INTO item_versions (item_id, rev_start, title, type, priority, difficulty, status) \
             VALUES (1, 2, 'x', 'improvement', 'high', 2, 'open')",
            params![],
        )
        .is_err());
}

#[test]
fn pr_status_is_stored_without_revision() {
    use giano_core::domain::{pr_summary, PrState, PrSummaryKind};
    use giano_core::github::PrStatus;
    let e = env();
    let p = project(&e);
    let a = e.items().create(p.id, &make("A"), None).unwrap();
    let b = e.items().create(p.id, &make("B"), None).unwrap();
    let pr2 = "https://github.com/acme/loja/pull/13";
    e.items().link_pr(&[a.item_id, b.item_id], PR, true).unwrap();
    e.items().link_pr(&[b.item_id], pr2, true).unwrap();
    e.items().link_pr(&[b.item_id], "https://gitlab.com/g/p/-/merge_requests/3", true).unwrap();
    let rev = e.items().latest_revision(p.id).unwrap();

    // Each GitHub URL once; GitLab is not read.
    assert_eq!(e.items().prs_to_check(p.id).unwrap(), vec![PR.to_string(), pr2.to_string()]);
    assert_eq!(e.items().store_pr_statuses(p.id, &[]).unwrap(), 0);

    let merged = PrStatus { state: PrState::Merged, merged_at: Some("2026-12-08T15:30:00Z".into()) };
    let open = PrStatus { state: PrState::Open, merged_at: None };
    let changed = e.items().store_pr_statuses(p.id, &[(PR.into(), merged.clone()), (pr2.into(), open.clone())]).unwrap();
    assert_eq!(changed, 2);
    assert_eq!(e.items().latest_revision(p.id).unwrap(), rev); // not versioned
    let prs = e.items().prs_by_item(p.id).unwrap();
    let pa = &prs[&a.item_id][0];
    assert_eq!((pa.state, pa.merged_at.as_deref()), (Some(PrState::Merged), Some("2026-12-08T15:30:00Z")));
    assert_eq!(pa.state_label.as_deref(), Some("Mergeado"));
    assert!(pa.checked_at.is_some());
    assert_eq!(pr_summary(&prs[&a.item_id]).unwrap().kind, PrSummaryKind::Merged);
    // B: one merged, one open, one never read (GitLab).
    let sb = pr_summary(&prs[&b.item_id]).unwrap();
    assert_eq!((sb.kind, sb.merged, sb.total), (PrSummaryKind::Partial, 1, 3));

    // Merged is final: only the open one is asked again; the same status is no change.
    assert_eq!(e.items().prs_to_check(p.id).unwrap(), vec![pr2.to_string()]);
    assert_eq!(e.items().store_pr_statuses(p.id, &[(pr2.into(), open)]).unwrap(), 0);
    assert_eq!(e.items().get(a.item_id, None).unwrap().unwrap().data.status, ItemStatus::Developed); // never moved
}
