//! Functional tests for issue #140, part 1 of #139: the Android project,
//! `android/`, as a developer and CI meet it: its build command, its CI job,
//! and the check that keeps Google Play services and Firebase out. Written
//! from the brief alone, before the build.
//!
//! The tests that run Gradle need a JDK and the Android SDK (`ANDROID_HOME`
//! or `android/local.properties`), and fetch what Gradle fetches. They are
//! marked `#[ignore]` and run on request:
//!
//! ```text
//! cargo test -p by-your-leave-dashboard --test issue140_android_build -- --include-ignored --test-threads 1
//! ```
//!
//! The app's own screens and flows (pairing, the pages, the theme, removal)
//! have no driver in this repository and no emulator in CI: they are
//! `verify-feature`'s.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

/// One Gradle build at a time: two at once in one project fight over its
/// lock, and each is heavy.
static GRADLE: Mutex<()> = Mutex::new(());

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn android() -> PathBuf {
    repo().join("android")
}

/// `gradlew` in `project`, as this platform runs it, with `args`. No daemon
/// is left running after the test.
fn gradlew(project: &Path, args: &[&str]) -> Output {
    let wrapper = if cfg!(windows) {
        project.join("gradlew.bat")
    } else {
        project.join("gradlew")
    };
    assert!(
        wrapper.is_file(),
        "no Gradle wrapper at {}",
        wrapper.display()
    );
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(&wrapper);
        c
    } else {
        Command::new(&wrapper)
    };
    c.args(args)
        .args(["--no-daemon", "--console=plain", "--stacktrace"])
        .current_dir(project)
        .output()
        .unwrap_or_else(|e| panic!("run {}: {e}", wrapper.display()))
}

fn transcript(o: &Output) -> String {
    format!(
        "exit {:?}\n--- stdout\n{}\n--- stderr\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Every file under `dir` whose name ends with `suffix`, skipping nothing.
fn files_ending(dir: &Path, suffix: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            files_ending(&p, suffix, out);
        } else if p.to_string_lossy().ends_with(suffix) {
            out.push(p);
        }
    }
}

/// The newest `aapt2` of the Android SDK's build tools.
fn aapt2() -> PathBuf {
    let sdk = std::env::var_os("ANDROID_HOME")
        .or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
        .map(PathBuf::from)
        .expect("ANDROID_HOME names the Android SDK");
    let mut tools: Vec<PathBuf> = std::fs::read_dir(sdk.join("build-tools"))
        .expect("the SDK has build-tools")
        .flatten()
        .map(|e| e.path())
        .collect();
    tools.sort();
    let name = if cfg!(windows) { "aapt2.exe" } else { "aapt2" };
    tools
        .iter()
        .rev()
        .map(|t| t.join(name))
        .find(|p| p.is_file())
        .expect("no aapt2 in the SDK's build-tools")
}

/// Copy `from` into `to`, leaving out Gradle's own state and build outputs.
fn copy_project(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let name = e.file_name();
        let skip = matches!(
            name.to_str(),
            Some("build" | ".gradle" | ".kotlin" | ".idea")
        );
        if skip {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            copy_project(&p, &to.join(&name));
        } else {
            std::fs::copy(&p, to.join(&name)).unwrap();
        }
    }
}

/// The build file of the project's application module: the one that
/// applies the Android application plugin, whether by id or from a version
/// catalogue.
fn application_build_file(project: &Path) -> PathBuf {
    let mut scripts = Vec::new();
    files_ending(project, "build.gradle.kts", &mut scripts);
    files_ending(project, "build.gradle", &mut scripts);
    scripts
        .into_iter()
        .filter(|p| !p.components().any(|c| c.as_os_str() == "build"))
        .find(|p| {
            std::fs::read_to_string(p).is_ok_and(|t| {
                (t.contains("com.android.application")
                    || t.contains("plugins.android.application)"))
                    && !t.contains("apply false")
            })
        })
        .unwrap_or_else(|| {
            panic!(
                "no module applies the Android application plugin in {}",
                project.display()
            )
        })
}

// -- the build -------------------------------------------------------------

/// Done when: "`cd android && ./gradlew assembleDebug test` builds the
/// generic app and passes its tests, locally ...". The build ends with a
/// debug APK of the generic app: `applicationId` `net.byyourleave.app`
/// [default], minSdk 30 (build notes).
#[test]
#[ignore = "needs a JDK and the Android SDK; runs Gradle"]
fn gradlew_assemble_debug_test_builds_the_generic_app_and_passes_its_tests() {
    let _one = GRADLE.lock().unwrap_or_else(|e| e.into_inner());
    let o = gradlew(&android(), &["assembleDebug", "test"]);
    assert!(o.status.success(), "{}", transcript(&o));

    let mut apks = Vec::new();
    files_ending(&android(), ".apk", &mut apks);
    let apks: Vec<_> = apks
        .into_iter()
        .filter(|p| {
            let s = p.to_string_lossy().replace('\\', "/");
            s.contains("/build/outputs/apk/debug/")
        })
        .collect();
    assert!(
        !apks.is_empty(),
        "no debug APK under android/**/build/outputs/apk/debug"
    );

    let badging = Command::new(aapt2())
        .args(["dump", "badging"])
        .arg(&apks[0])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&badging.stdout);
    assert!(badging.status.success(), "{}", transcript(&badging));
    assert!(
        text.contains("package: name='net.byyourleave.app'"),
        "the APK is not net.byyourleave.app: {}",
        text.lines().next().unwrap_or("")
    );
    assert!(
        text.lines()
            .any(|l| l == "minSdkVersion:'30'" || l == "sdkVersion:'30'"),
        "the APK's minSdk is not 30"
    );
}

/// Behavior: "Libraries: none from Google Play services or Firebase; the
/// project's dependency check fails the build if one appears [default: a
/// Gradle task listing forbidden groups `com.google.android.gms`,
/// `com.google.firebase`]." A copy of the project builds; the same copy
/// with a dependency from either group does not, and the failure names the
/// group, not a download that failed.
#[test]
#[ignore = "needs a JDK and the Android SDK; runs Gradle"]
fn a_dependency_from_play_services_or_firebase_fails_the_build() {
    let _one = GRADLE.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("android");
    assert!(
        android().is_dir(),
        "no Android project at {}",
        android().display()
    );
    copy_project(&android(), &project);

    // The copy builds as it is: what fails below is the dependency.
    let o = gradlew(&project, &["assembleDebug"]);
    assert!(
        o.status.success(),
        "the copy does not build: {}",
        transcript(&o)
    );

    let script = application_build_file(&project);
    let original = std::fs::read_to_string(&script).unwrap();
    for (group, coordinate) in [
        (
            "com.google.android.gms",
            "com.google.android.gms:play-services-basement:18.5.0",
        ),
        (
            "com.google.firebase",
            "com.google.firebase:firebase-common:21.0.0",
        ),
    ] {
        // `implementation("...")` reads the same in Kotlin and in Groovy.
        std::fs::write(
            &script,
            format!("{original}\ndependencies {{\n    implementation(\"{coordinate}\")\n}}\n"),
        )
        .unwrap();
        let o = gradlew(&project, &["assembleDebug"]);
        let all = transcript(&o);
        assert!(
            !o.status.success(),
            "{coordinate} did not fail the build: {all}"
        );
        assert!(
            all.contains(group),
            "the failure does not name {group}: {all}"
        );
        assert!(
            !all.contains("Could not resolve") && !all.contains("Could not find"),
            "the build failed resolving {coordinate}, not on the check: {all}"
        );
    }
    std::fs::write(&script, original).unwrap();
}

/// Build notes: "Gradle with the wrapper committed". The Done-when command
/// is `./gradlew`, so the wrapper is in git (staged counts), and `gradlew`
/// is executable for the Linux runner.
#[test]
fn the_gradle_wrapper_is_in_git_and_gradlew_is_executable() {
    let o = Command::new("git")
        .args([
            "ls-files",
            "--stage",
            "--",
            "android/gradlew",
            "android/gradlew.bat",
            "android/gradle/wrapper/gradle-wrapper.jar",
            "android/gradle/wrapper/gradle-wrapper.properties",
        ])
        .current_dir(repo())
        .output()
        .expect("run git");
    assert!(o.status.success(), "{}", transcript(&o));
    let listed = String::from_utf8_lossy(&o.stdout);
    for file in [
        "android/gradlew",
        "android/gradlew.bat",
        "android/gradle/wrapper/gradle-wrapper.jar",
        "android/gradle/wrapper/gradle-wrapper.properties",
    ] {
        assert!(
            listed.lines().any(|l| l.ends_with(&format!("\t{file}"))),
            "{file} is not in git: {listed}"
        );
    }
    let gradlew = listed
        .lines()
        .find(|l| l.ends_with("\tandroid/gradlew"))
        .unwrap();
    assert!(
        gradlew.starts_with("100755 "),
        "android/gradlew is not executable in git: {gradlew}"
    );
}

// -- the CI job ------------------------------------------------------------

fn workflow() -> String {
    std::fs::read_to_string(repo().join(".github/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n")
}

/// The lines of job `name` in the workflow `text`: from `  name:` under
/// `jobs:` to the next job or top-level key.
fn job<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let jobs = text.find("\njobs:\n")? + "\njobs:\n".len();
    let rest = &text[jobs..];
    let head = format!("  {name}:");
    let mut start = None;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let key_at = |indent: usize| {
            line.len() > indent
                && line[..indent].bytes().all(|b| b == b' ')
                && !line[indent..].starts_with([' ', '#', '\n'])
        };
        match start {
            None if line.trim_end() == head => start = Some(offset),
            Some(s) if key_at(2) || key_at(0) => return Some(&rest[s..offset]),
            _ => {}
        }
        offset += line.len();
    }
    start.map(|s| &rest[s..])
}

/// The jobs job `block` names under `needs:`, inline or as a list.
fn needs(block: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_list = false;
    for line in block.lines() {
        let t = line.trim();
        if in_list {
            match t.strip_prefix("- ") {
                Some(n) => {
                    out.push(n.trim().to_owned());
                    continue;
                }
                None => in_list = false,
            }
        }
        if line.starts_with("    needs:") {
            let v = t["needs:".len()..].trim();
            if v.is_empty() {
                in_list = true;
            } else {
                out.extend(
                    v.trim_matches(['[', ']'])
                        .split(',')
                        .map(|n| n.trim().to_owned())
                        .filter(|n| !n.is_empty()),
                );
            }
        }
    }
    out
}

/// Done when: "... and in a new CI job, `android`, with `timeout-minutes`."
/// The job's own limit, at the job's level, and the Done-when command run
/// in `android/`.
#[test]
fn ci_has_an_android_job_with_a_time_limit_that_runs_the_build() {
    let text = workflow();
    let block = job(&text, "android").expect("no job `android` in .github/workflows/ci.yml");
    let limit = block
        .lines()
        .find_map(|l| l.strip_prefix("    timeout-minutes:"))
        .unwrap_or_else(|| panic!("the job `android` has no timeout-minutes of its own:\n{block}"));
    assert!(
        limit.trim().parse::<u32>().is_ok_and(|m| m > 0),
        "timeout-minutes is not a number of minutes: {limit}"
    );
    assert!(
        block
            .lines()
            .any(|l| l.contains("./gradlew") && l.contains("assembleDebug") && l.contains(" test")),
        "the job does not run `./gradlew assembleDebug test`:\n{block}"
    );
    assert!(
        block.contains("working-directory: android") || block.contains("cd android"),
        "the job does not run Gradle in android/:\n{block}"
    );
}

/// Done when: "The job runs only when `android/**`,
/// `crates/by-your-leave-dashboard/pages/**` or the workflow change." The
/// three paths are named by the job, or by a job it needs, to decide
/// whether it runs.
#[test]
fn ci_runs_the_android_job_only_when_the_app_the_pages_or_the_workflow_change() {
    let text = workflow();
    let block = job(&text, "android").expect("no job `android` in .github/workflows/ci.yml");
    let mut deciding = vec![block.to_owned()];
    for n in needs(block) {
        deciding.push(
            job(&text, &n)
                .unwrap_or_else(|| panic!("no job {n}"))
                .to_owned(),
        );
    }
    let deciding = deciding.join("\n");
    for path in ["android/**", "crates/by-your-leave-dashboard/pages/**"] {
        assert!(
            deciding.contains(path),
            "the job `android` does not decide on {path}:\n{deciding}"
        );
    }
    assert!(
        deciding.contains(".github/workflows/ci.yml") || deciding.contains(".github/workflows/**"),
        "the job `android` does not decide on the workflow:\n{deciding}"
    );
    assert!(
        block.lines().any(|l| l.starts_with("    if:")),
        "the job `android` runs whatever changed: it has no `if:`:\n{block}"
    );
}
