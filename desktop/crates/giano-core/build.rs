//! Embeds the schema migrations: the SAME `.sql` files the Python CLI/TUI use
//! (`src/giano/migrations/NNNN_descricao.sql` at the repository root), so there is one
//! source for both stacks. Generates `$OUT_DIR/migrations.rs` with the `MIGRATIONS` list.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dir = manifest.join("../../../src/giano/migrations");
    let dir = dir
        .canonicalize()
        .unwrap_or_else(|e| panic!("pasta de migrações {} não encontrada: {e}", dir.display()));
    println!("cargo:rerun-if-changed={}", dir.display());

    let mut found: Vec<(i64, String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("sql") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let stem = path.file_stem().unwrap().to_str().unwrap().to_string();
        let (num, desc) = stem.split_at(stem.find('_').unwrap_or(0));
        let valid = num.len() == 4
            && num.bytes().all(|b| b.is_ascii_digit())
            && desc.len() > 1
            && !desc.ends_with('_')
            && !desc[1..].contains("__")
            && desc[1..].bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !valid {
            panic!("Migração com nome inválido: {stem}.sql (esperado NNNN_descricao.sql)");
        }
        found.push((num.parse().unwrap(), stem, path));
    }
    found.sort();
    for (expected, (version, name, _)) in found.iter().enumerate() {
        if *version != expected as i64 + 1 {
            panic!("Migrações fora de sequência: esperado {:04}, achado {name}", expected + 1);
        }
    }

    let mut out = String::from("pub const MIGRATIONS: &[Migration] = &[\n");
    for (version, name, path) in &found {
        out.push_str(&format!(
            "    Migration {{ version: {version}, name: {name:?}, sql: include_str!({:?}) }},\n",
            path.display().to_string()
        ));
    }
    out.push_str("];\n");
    let dest = PathBuf::from(env::var("OUT_DIR").unwrap()).join("migrations.rs");
    fs::write(dest, out).unwrap();
}
