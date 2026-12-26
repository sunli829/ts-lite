use std::process::Command;

#[test]
fn tsl_doc_generates_project_and_stdlib_html_with_exclusions_and_themes() {
    let bin = env!("CARGO_BIN_EXE_tsl");
    let root = std::env::temp_dir().join(format!("tsl-cli-doc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("src");
    std::fs::create_dir_all(&proj).unwrap();

    std::fs::write(
        proj.join("greeter.ts"),
        r#"/**
 * Greeting utilities for demo project.
 * @module
 */

/** Options for greeting formatting. */
export interface GreetOptions {
  /** Whether to shout in uppercase. */
  loud?: boolean;
}

/**
 * Formats a friendly greeting.
 * @param name - Person to greet.
 * @param opts - Optional formatting settings.
 * @returns The formatted greeting string.
 * @example
 * ```ts
 * const msg = greet("Alice", { loud: true });
 * ```
 */
export function greet(name: string, opts?: GreetOptions): string {
  const s = `Hello, ${name}!`;
  return opts !== undefined && opts.loud === true ? s.toUpperCase() : s;
}
"#,
    )
    .unwrap();

    std::fs::write(
        proj.join("internal_util.ts"),
        "/** Secret helper. */\nexport function helper(): number { return 1; }\n",
    )
    .unwrap();

    // 1. Default invocation: includes project + stdlib + unified Globals, never
    //    private native:* Rust modules.
    let out_full = root.join("out_full");
    let res = Command::new(bin)
        .args(["doc", "-o"])
        .arg(&out_full)
        .arg(&proj)
        .output()
        .expect("run tsl doc");
    assert!(
        res.status.success(),
        "tsl doc failed:\n{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let index_html = std::fs::read_to_string(out_full.join("index.html")).unwrap();
    assert!(index_html.contains("greeter"));
    assert!(index_html.contains(">buffer<"));
    assert!(index_html.contains(">fs<"));
    assert!(index_html.contains("modules/globals.html"));
    assert!(index_html.contains("id=\"doc-frame\""));
    assert!(!index_html.contains("globals/promise"));
    assert!(!index_html.contains("native:core"));
    assert!(!index_html.contains("native:fs"));
    assert!(!index_html.contains("tsl:buffer"));

    let globals_html = std::fs::read_to_string(out_full.join("modules/globals.html")).unwrap();
    assert!(globals_html.contains("Promise"));
    assert!(globals_html.contains("RegExp"));
    assert!(globals_html.contains("WeakMap"));

    let greeter_html =
        std::fs::read_to_string(out_full.join("modules/project-greeter.html")).unwrap();
    assert!(greeter_html.contains("Formats a friendly greeting."));
    assert!(greeter_html.contains("Person to greet."));
    assert!(greeter_html.contains("GreetOptions"));

    let search_js = std::fs::read_to_string(out_full.join("assets/search-index.js")).unwrap();
    assert!(search_js.contains("greet"));
    assert!(search_js.contains("Buffer"));
    assert!(search_js.contains("Promise"));

    // 2. `--no-std --theme tokyo-night --title "My Project" --exclude
    //    internal`: project-only docs.
    let out_proj = root.join("out_proj");
    let res2 = Command::new(bin)
        .args([
            "doc",
            "--no-std",
            "--theme",
            "tokyo-night",
            "--title",
            "My Project",
            "--exclude",
            "internal",
            "-o",
        ])
        .arg(&out_proj)
        .arg(&proj)
        .output()
        .expect("run tsl doc --no-std");
    assert!(
        res2.status.success(),
        "tsl doc --no-std failed:\n{}",
        String::from_utf8_lossy(&res2.stderr)
    );
    let index2 = std::fs::read_to_string(out_proj.join("index.html")).unwrap();
    assert!(index2.contains("My Project"));
    assert!(index2.contains("data-default-theme=\"tokyo-night\""));
    assert!(index2.contains("greeter"));
    assert!(!index2.contains("internal_util"));
    assert!(!index2.contains("modules/stdlib-buffer.html"));
    assert!(!index2.contains("modules/globals.html"));

    let _ = std::fs::remove_dir_all(&root);
}
