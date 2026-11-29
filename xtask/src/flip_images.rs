//! `cargo xtask fetch-flip-images`: NVIDIA's FLIP sample images, for the FLIP reference test
//! (N-05, D-23). They are 4 to 11 MB each, too big for `testdata/`, so they are downloaded from
//! the pinned commit into `.flip/` (git-ignored) and checked against pinned SHA-256 sums.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Result, bail};

use crate::ffmpeg::sha256;
use crate::tools::{require, run as run_cmd, workspace_root};

const COMMIT: &str = "d3ab02a4425eb167d8a4021b382a2bafc6e6c838";

const IMAGES: &[(&str, &str)] = &[
    ("reference.png", "2ef97595be5d17ea33bddb272afcf67b76842d91c625611c249e455072d4d653"),
    ("test.png", "554504b6c0183d66fb931a5f61b204ed805dfa81d3d5f28921cfcf38514243a3"),
    ("reference.exr", "0c485c771f230b235d51b9906f070efef77a674553cbb6f571878d71d720931c"),
    ("test.exr", "9b287015e9ce0b449d542be8051773de929d44a383445d8cf0e8c99a664533b2"),
];

pub(crate) fn run(args: &[String]) -> Result<()> {
    if !args.is_empty() {
        bail!("fetch-flip-images takes no arguments");
    }
    let dir = fetch()?;
    println!("==> FLIP sample images in {}", dir.display());
    Ok(())
}

/// Downloads whatever is missing or doesn't match its checksum. Returns the directory.
pub(crate) fn fetch() -> Result<PathBuf> {
    let dir = workspace_root().join(".flip");
    std::fs::create_dir_all(&dir)?;
    for (name, expected) in IMAGES {
        let path = dir.join(name);
        if path.exists() && sha256(&path)? == *expected {
            continue;
        }
        require("curl", "install curl")?;
        let url = format!("https://raw.githubusercontent.com/NVlabs/flip/{COMMIT}/images/{name}");
        println!("==> downloading {url}");
        let partial = path.with_extension("partial");
        run_cmd(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&partial).arg(&url))?;
        let actual = sha256(&partial)?;
        if actual != *expected {
            bail!("checksum mismatch for {name}: expected {expected}, got {actual}");
        }
        std::fs::rename(&partial, &path)?;
    }
    Ok(dir)
}
