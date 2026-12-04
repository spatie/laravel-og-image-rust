//! Makes every Markdown guide available to rustdoc's doctest runner.

use std::{env, fmt::Write, fs, io, path::Path};

/// Pages about an optional backend, named after its Cargo feature, compile only with that feature.
const FEATURE_PAGES: [&str; 1] = ["takumi"];

fn collect_pages(directory: &Path, pages: &mut Vec<std::path::PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_pages(&path, pages)?;
        } else if path.extension().is_some_and(|extension| extension == "md") {
            pages.push(path);
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=docs");
    let mut pages = Vec::new();
    collect_pages(Path::new("docs"), &mut pages)?;
    pages.sort();

    let mut tests = String::new();
    for (index, path) in pages.iter().enumerate() {
        if let Some(feature) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| FEATURE_PAGES.contains(stem))
        {
            writeln!(tests, "#[cfg(feature = {feature:?})]")
                .expect("writing to a String cannot fail");
        }
        // A Rust string literal also escapes Windows paths and quotes in paths.
        let path = fs::canonicalize(path)?;
        writeln!(
            tests,
            "#[doc = include_str!({:?})]\nmod page_{index} {{}}",
            path.to_str().ok_or_else(|| io::Error::new(
                io::ErrorKind::InvalidData,
                "Documentation paths must be UTF-8"
            ))?
        )
        .expect("writing to a String cannot fail");
    }
    fs::write(
        Path::new(&env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR")).join("documentation.rs"),
        tests,
    )
}
