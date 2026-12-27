//! Bettet die Spielbeschreibungen `games/*.json` ein, als Liste von (Schlüssel, Inhalt). Geprüft werden sie erst im
//! Programm: Eine fehlerhafte Beschreibung soll nur ihr eigenes Spiel betreffen.
use std::{env, fmt::Write, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=games");
    let dir = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("games");
    let mut files: Vec<_> = fs::read_dir(dir).into_iter().flatten().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    let mut code = String::from("&[\n");
    for f in files { writeln!(code, "({:?}, include_str!({f:?})),", f.file_stem().unwrap().to_str().unwrap()).unwrap(); }
    code.push(']');
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("games.rs"), code).unwrap();
}
