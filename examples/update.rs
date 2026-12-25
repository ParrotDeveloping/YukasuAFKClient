//! Tries the updater for real, on a copy: `cargo run --example update -- <kopya.exe> <sürüm>`
//! pretends to be the given version and replaces the copy with the latest release.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::path::Path::new(&args[0]);
    let found = yukasu_afk::update::check(&args[1]).unwrap();
    println!("{found:?}");
    if let Some(release) = found {
        yukasu_afk::update::install(&release, exe, |p| if p % 25 == 0 { println!("%{p}") }).unwrap();
        println!("kuruldu");
    }
}
