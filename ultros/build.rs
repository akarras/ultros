use std::{env, fs, path::PathBuf, process::Command};

// Emit GIT_HASH for use via `env!("GIT_HASH")`. Falls back to "dirty" when git
// is unavailable, the working tree isn't a real git checkout (worktree pointer
// files don't resolve inside containers, archives have no .git, etc.), or
// `git rev-parse` otherwise fails. Replaces the `git-const` proc-macro which
// hard-panics in those cases.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    build_app_icons();
    rerun_when_head_moves();
    let git_hash =
        git_stdout(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "dirty".to_string());
    println!("cargo:rustc-env=GIT_HASH={git_hash}");
}

// Browser tabs, home screens and installed apps ask for different sizes.
// A PNG copied to each filename still has the source's intrinsic dimensions,
// which browsers can reject when they validate the install manifest.
fn build_app_icons() {
    const SOURCE: &str = "static/images/gil.png";
    println!("cargo:rerun-if-changed={SOURCE}");
    let source = image::open(SOURCE).expect("read the gil mark");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("app-icons");
    fs::create_dir_all(&out).unwrap();
    let scaled = |size| source.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
    for (size, filename) in [
        (16, "favicon-16x16.png"),
        (32, "favicon-32x32.png"),
        (32, "favicon.ico"),
        (180, "apple-touch-icon.png"),
    ] {
        scaled(size).save(out.join(filename)).unwrap();
    }
    for size in [192, 512] {
        let rgba = scaled(size).into_rgba8();
        let encoded = webp::Encoder::from_rgba(&rgba, size, size).encode(90.0);
        fs::write(
            out.join(format!("android-chrome-{size}x{size}.webp")),
            &*encoded,
        )
        .unwrap();
    }
}

// The hash must track commits, so rerun when HEAD or the reflog changes.
// `--git-path` resolves inside worktrees; when git is unavailable nothing is
// emitted and the "dirty" fallback behaves as before.
fn rerun_when_head_moves() {
    for name in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git_stdout(&["rev-parse", "--git-path", name]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

fn git_stdout(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
