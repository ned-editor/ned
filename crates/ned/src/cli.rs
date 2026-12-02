//! Command-line argument parsing, health diagnostics, and asset fetching for the Ned editor binary.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use ned_config::dirs::{
    config_dir, find_workspace_root, global_config_file, workspace_config_file,
};

/// GitHub repository for runtime assets.
const RUNTIME_REPO: &str = "https://github.com/ned-editor/ned.git";
/// Runtime directory within the repo.
const RUNTIME_SUBDIR: &str = "runtime";

/// Target file to open into an editor buffer, with an optional one-based initial cursor line.
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct file_target {
    /// File path on disk.
    pub path: PathBuf,
    /// 1-based initial cursor line if specified via `+line` or `file:line`.
    pub line: Option<usize>,
}

impl file_target {
    /// Constructs a new `file_target`.
    #[must_use]
    pub fn new(path: PathBuf, line: Option<usize>) -> Self {
        Self { path, line }
    }
}

impl AsRef<Path> for file_target {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl std::ops::Deref for file_target {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

/// Command line parsing errors.
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum cli_error {
    /// An unknown or unexpected argument flag was supplied.
    unknown_option(String),
    /// An option flag was supplied without its required parameter value.
    missing_value(String),
}

impl std::fmt::Display for cli_error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::unknown_option(opt) => write!(f, "error: unexpected argument '{opt}' found"),
            Self::missing_value(opt) => write!(f, "error: option '{opt}' requires a value"),
        }
    }
}

impl std::error::Error for cli_error {}

/// Parsed command line options and execution parameters for Ned.
///
/// The boolean flags are independent CLI toggles; grouping them into enums would add
/// indirection without improving clarity, so the excessive-bools lint is allowed here.
#[allow(non_camel_case_types)]
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct cli_args {
    /// Print help information and exit.
    pub help: bool,
    /// Print version information and exit.
    pub version: bool,
    /// Print health diagnostics and system capabilities, then exit.
    pub health: bool,
    /// Optional language name for language-specific health check.
    pub health_language: Option<String>,
    /// Run full first-time setup: install themes, grammars, and languages.toml into ~/.ned/runtime/
    pub setup: bool,
    /// Bypass confirmation and force overwrite of existing files during fetch.
    pub force: bool,
    /// Skip loading workspace and global configuration files.
    pub no_config: bool,
    /// Path to an explicit custom configuration file.
    pub config: Option<PathBuf>,
    /// Path to an explicit custom runtime directory.
    pub runtime: Option<PathBuf>,
    /// Explicit theme override for the session.
    pub theme: Option<String>,
    /// List of file targets to open into editor buffers.
    pub files: Vec<file_target>,
}

impl cli_args {
    /// Parses command-line arguments (excluding program name).
    ///
    /// # Errors
    ///
    /// Returns `cli_error::unknown_option` if an unrecognized option flag is encountered before `--`.
    /// Returns `cli_error::missing_value` if an option requiring a parameter is missing its value.
    ///
    /// # Panics
    ///
    /// Never panics: the `files.last().unwrap()` call is guarded by a preceding
    /// `!parsed.files.is_empty()` check.
    pub fn parse<S: AsRef<str>, I: IntoIterator<Item = S>>(args: I) -> Result<Self, cli_error> {
        let mut parsed = Self::default();
        let mut iter = args.into_iter();
        let mut pending_line: Option<usize> = None;

        while let Some(arg) = iter.next() {
            let s = arg.as_ref();

            if s == "--" {
                // All remaining tokens are treated as file targets, even if starting with '-'
                for rem in iter {
                    let r = rem.as_ref();
                    let (path, line) = parse_file_and_line(r);
                    let resolved_line = line.or_else(|| pending_line.take());
                    parsed.files.push(file_target::new(path, resolved_line));
                }
                break;
            }

            if s == "-h" || s == "--help" {
                parsed.help = true;
            } else if s == "-v" || s == "-V" || s == "--version" {
                parsed.version = true;
            } else if s == "--health" {
                parsed.health = true;
                // Check if next arg is a language name (not starting with -)
                if let Some(next) = iter.next() {
                    if !next.as_ref().starts_with('-') {
                        parsed.health_language = Some(next.as_ref().to_string());
                    } else {
                        // Put it back by using a peekable iterator approach - just handle as file
                        // Actually we can't easily put back, so we treat it as a file
                        // But since --health is a flag that exits, this shouldn't happen in practice
                        // For safety, if it starts with -, treat as potential file with +line
                        let (path, line) = parse_file_and_line(next.as_ref());
                        let resolved_line = line.or_else(|| pending_line.take());
                        parsed.files.push(file_target::new(path, resolved_line));
                    }
                }
            } else if s == "--setup" {
                parsed.setup = true;
            } else if s == "-f" || s == "--force" {
                parsed.force = true;
            } else if s == "--no-config" {
                parsed.no_config = true;
            } else if s == "-c" || s == "--config" {
                if let Some(cfg_path) = iter.next() {
                    parsed.config = Some(PathBuf::from(cfg_path.as_ref()));
                } else {
                    return Err(cli_error::missing_value("--config".to_string()));
                }
            } else if let Some(stripped) = s.strip_prefix("--config=") {
                parsed.config = Some(PathBuf::from(stripped));
            } else if s == "-r" || s == "--runtime" {
                if let Some(rt_path) = iter.next() {
                    parsed.runtime = Some(PathBuf::from(rt_path.as_ref()));
                } else {
                    return Err(cli_error::missing_value("--runtime".to_string()));
                }
            } else if let Some(stripped) = s.strip_prefix("--runtime=") {
                parsed.runtime = Some(PathBuf::from(stripped));
            } else if s == "-t" || s == "--theme" {
                if let Some(th_name) = iter.next() {
                    parsed.theme = Some(th_name.as_ref().to_string());
                } else {
                    return Err(cli_error::missing_value("--theme".to_string()));
                }
            } else if let Some(stripped) = s.strip_prefix("--theme=") {
                parsed.theme = Some(stripped.to_string());
            } else if let Some(stripped) = s.strip_prefix('+') {
                if let Ok(line_num) = stripped.parse::<usize>() {
                    if !parsed.files.is_empty() && parsed.files.last().unwrap().line.is_none() {
                        let last_idx = parsed.files.len() - 1;
                        parsed.files[last_idx].line = Some(line_num);
                    } else {
                        pending_line = Some(line_num);
                    }
                } else {
                    return Err(cli_error::unknown_option(s.to_string()));
                }
            } else if s.starts_with('-') && s != "-" {
                return Err(cli_error::unknown_option(s.to_string()));
            } else {
                let (path, line) = parse_file_and_line(s);
                let resolved_line = line.or_else(|| pending_line.take());
                parsed.files.push(file_target::new(path, resolved_line));
            }
        }

        Ok(parsed)
    }

    /// Returns standard help documentation text.
    #[must_use]
    pub fn help_text() -> &'static str {
        concat!(
            "ned: fast, disciplined modal terminal text editor\n\n",
            "Usage: ned [OPTIONS] [FILES]...\n\n",
            "Arguments:\n",
            "  [FILES]...               Files to open in editor buffers (+<line> or <file>:<line>)\n\n",
            "Options:\n",
            "  -c, --config <FILE>      Specify path to config file\n",
            "  -r, --runtime <DIR>      Specify path to runtime directory\n",
            "  -t, --theme <NAME>       Specify theme override for the session\n",
            "      --no-config          Skip loading workspace and global config files\n",
            "      --health [LANG]      Print health diagnostics (optionally for a language: rust, python, etc.)\n",
            "      --setup              Run first-time setup: install themes, grammars, and languages.toml\n",
            "  -f, --force              Force overwrite existing files during setup\n",
            "  -h, --help               Print help information\n",
            "  -V, -v, --version        Print version information\n",
            "      --                   Stop parsing command line options\n"
        )
    }

    /// Returns version text.
    #[must_use]
    pub fn version_text() -> String {
        format!("ned {}", env!("CARGO_PKG_VERSION"))
    }

    /// Returns paths to all files specified on the command line.
    #[must_use]
    pub fn file_paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| f.path.clone()).collect()
    }

    /// Executes the `--health` command, outputting configuration and environment diagnostics.
    ///
    /// # Errors
    ///
    /// Returns `io::Error` if stdout writing fails.
    pub fn run_health(&self) -> io::Result<()> {
        let mut out = io::stdout().lock();

        writeln!(out, "Ned Health & System Diagnostics")?;
        writeln!(out, "================================")?;
        writeln!(out)?;

        // 1. Configuration diagnostics
        writeln!(out, "Configuration:")?;
        if let Some(ref explicit_cfg) = self.config {
            let status = if explicit_cfg.is_file() {
                "found"
            } else {
                "missing"
            };
            writeln!(
                out,
                "  Explicit config:  {} (status: {})",
                explicit_cfg.display(),
                status
            )?;
        } else {
            let global_cfg = global_config_file();
            let global_status = if global_cfg.is_file() {
                "found"
            } else {
                "missing"
            };
            writeln!(
                out,
                "  Global config:    {} (status: {})",
                global_cfg.display(),
                global_status
            )?;

            match workspace_config_file() {
                Some(ws_cfg) => {
                    let ws_status = if ws_cfg.is_file() { "found" } else { "missing" };
                    writeln!(
                        out,
                        "  Workspace config: {} (status: {})",
                        ws_cfg.display(),
                        ws_status
                    )?;
                }
                None => {
                    writeln!(out, "  Workspace config: none detected")?;
                }
            }
        }

        if self.no_config {
            writeln!(out, "  Config loading:   bypassed (--no-config active)")?;
        }

        if let Some(ref theme_override) = self.theme {
            writeln!(out, "  Theme override:   {theme_override}")?;
        }
        writeln!(out)?;

        // 2. Runtime directory diagnostics
        writeln!(out, "Runtime:")?;
        let active_runtime = if let Some(ref rt) = self.runtime {
            rt.clone()
        } else {
            let ws_rt = find_workspace_root().join("runtime");
            if ws_rt.is_dir() {
                ws_rt
            } else {
                config_dir().join("runtime")
            }
        };

        let rt_exists = active_runtime.is_dir();
        let (themes_count, grammars_count) = count_runtime_assets(&active_runtime);
        let total_assets = themes_count + grammars_count;

        writeln!(
            out,
            "  Runtime path:     {} (status: {})",
            active_runtime.display(),
            if rt_exists { "found" } else { "missing" }
        )?;
        writeln!(
            out,
            "  Asset count:      {total_assets} total ({themes_count} themes, {grammars_count} grammars)"
        )?;
        writeln!(out)?;

        // 3. Clipboard diagnostics
        writeln!(out, "System Capabilities:")?;
        let clip_provider = ned_core::clipboard::provider_name();
        writeln!(out, "  Clipboard:        {clip_provider}")?;

        // 4. Git diagnostics
        let git_version = match Command::new("git").arg("--version").output() {
            Ok(cmd_out) if cmd_out.status.success() => {
                String::from_utf8_lossy(&cmd_out.stdout).trim().to_string()
            }
            _ => "not found / unavailable".to_string(),
        };
        writeln!(out, "  Git executable:   {git_version}")?;

        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let git_status = match ned_git::discover_repo(&cwd) {
            Some(root) => {
                let head = ned_git::read_head(&root).unwrap_or_else(|| "detached".to_string());
                format!("active repository at {} (head: {head})", root.display())
            }
            None => "not inside a git repository".to_string(),
        };
        writeln!(out, "  Git repository:   {git_status}")?;

        // 5. Terminal true-color and color capabilities
        let colorterm = env::var("COLORTERM").unwrap_or_default();
        let term = env::var("TERM").unwrap_or_default();

        let true_color_status = match colorterm.as_str() {
            "truecolor" | "24bit" => "supported (24-bit RGB, COLORTERM=truecolor)",
            _ => {
                if term.contains("direct") || term.contains("truecolor") {
                    "supported (24-bit RGB, indicated by TERM)"
                } else {
                    "unsupported / unindicated (COLORTERM unset)"
                }
            }
        };
        writeln!(out, "  Terminal true-color: {true_color_status}")?;

        let color_status = if term.is_empty() || term == "dumb" {
            "monochrome / disabled (TERM=dumb or unset)"
        } else if term.contains("256color") {
            "256-color palette supported (TERM=256color)"
        } else {
            "standard ANSI palette supported"
        };
        writeln!(out, "  Terminal colors:  {color_status}")?;

        out.flush()
    }

    /// Executes the `--health <language>` command, outputting language-specific diagnostics.
    ///
    /// # Errors
    ///
    /// Returns `io::Error` if stdout writing fails.
    pub fn run_health_for_language(&self, lang_name: &str) -> io::Result<()> {
        let mut out = io::stdout().lock();

        // Load config to get language definitions
        let config = ned_config::ned_config::load_with_paths(self.config.as_deref(), self.runtime.as_deref());

        // Find the language in config using public API
        let lang = config.languages.get(lang_name);

        writeln!(out, "Ned Language Health: {lang_name}")?;
        writeln!(out, "========================")?;
        writeln!(out)?;

        if let Some(lang) = lang {
            writeln!(out, "Language Definition:")?;
            writeln!(out, "  Name:             {}", lang.name)?;
            if let Some(ref scope) = lang.scope {
                writeln!(out, "  Scope:            {scope}")?;
            }
            writeln!(out, "  File types:       {}", lang.file_types.join(", "))?;
            if let Some(ref grammar) = lang.grammar {
                writeln!(out, "  Grammar:          {grammar}")?;
            }
            if let Some(ref comment) = lang.comment_token {
                writeln!(out, "  Comment token:    {comment}")?;
            }
            if let Some(ref block) = lang.block_comment_tokens {
                writeln!(out, "  Block comments:   {} / {}", block[0], block[1])?;
            }
            if let Some(ref indent) = lang.indent {
                writeln!(out, "  Indent:           tab-width={}, unit='{}'", indent.tab_width, indent.unit.escape_debug())?;
                if !indent.increase.is_empty() {
                    writeln!(out, "    Increase:       {}", indent.increase.join(", "))?;
                }
                if !indent.decrease.is_empty() {
                    writeln!(out, "    Decrease:       {}", indent.decrease.join(", "))?;
                }
            }
            if !lang.roots.is_empty() {
                writeln!(out, "  Project roots:    {}", lang.roots.join(", "))?;
            }

            // LSP configuration
            writeln!(out)?;
            writeln!(out, "LSP Support:")?;
            if let Some(ref ls) = lang.language_server {
                writeln!(out, "  Enabled:          yes")?;
                writeln!(out, "  Command:          {}", ls.command)?;
                if !ls.args.is_empty() {
                    writeln!(out, "  Args:             {}", ls.args.join(" "))?;
                }
                // Check if LSP binary exists
                let lsp_exists = Command::new(&ls.command).arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
                writeln!(out, "  Binary found:     {}", if lsp_exists { "yes" } else { "no (install required)" })?;
            } else {
                writeln!(out, "  Enabled:          no (no language-server configured)")?;
            }

            // Grammar file check
            writeln!(out)?;
            writeln!(out, "Syntax Highlighting:")?;
            let active_runtime = if let Some(ref rt) = self.runtime {
                rt.clone()
            } else {
                let ws_rt = find_workspace_root().join("runtime");
                if ws_rt.is_dir() {
                    ws_rt
                } else {
                    config_dir().join("runtime")
                }
            };
            if let Some(ref grammar) = lang.grammar {
                let grammar_path = active_runtime.join("grammars").join(format!("{grammar}.json"));
                writeln!(out, "  Grammar file:     {}", grammar_path.display())?;
                writeln!(out, "  Status:           {}", if grammar_path.is_file() { "found" } else { "missing" })?;
            } else {
                writeln!(out, "  Grammar:          not specified")?;
            }

            // Theme check
            writeln!(out)?;
            writeln!(out, "Theme:")?;
            let theme_name = self.theme.as_deref().unwrap_or(&config.editor.theme);
            writeln!(out, "  Active theme:     {theme_name}")?;

        } else {
            writeln!(out, "Language '{lang_name}' not found in configuration.")?;
            writeln!(out)?;
            writeln!(out, "Available languages (from runtime):")?;
            // Known languages from built-in runtime/languages.toml
            let known = [
                ("rust", "rs", "rust-analyzer"),
                ("toml", "toml", "none"),
                ("json", "json", "none"),
                ("python", "py,pyi", "pylsp"),
                ("markdown", "md,markdown", "none"),
                ("c", "c,h", "clangd"),
                ("cpp", "cpp,cc,cxx,hpp,hh,hxx", "clangd"),
                ("javascript", "js,mjs,cjs", "typescript-language-server"),
                ("typescript", "ts,mts,cts", "typescript-language-server"),
                ("bash", "sh,bash", "bash-language-server"),
                ("html", "html,htm", "vscode-html-language-server"),
                ("css", "css", "vscode-css-language-server"),
            ];
            for (name, exts, lsp) in known {
                writeln!(out, "  {name} ({exts}) - LSP: {lsp}")?;
            }
        }

        out.flush()
    }

    /// Runs full first-time setup: clones the runtime repo and copies themes, grammars, languages.toml, and config.toml.
    ///
    /// # Errors
    ///
    /// Returns `io::Error` if creating directories, cloning, or writing files fails.
    pub fn run_setup(&self) -> io::Result<()> {
        let runtime_dir = if let Some(ref rt) = self.runtime {
            rt.clone()
        } else {
            config_dir().join("runtime")
        };

        let themes_dir = runtime_dir.join("themes");
        let grammars_dir = runtime_dir.join("grammars");

        fs::create_dir_all(&themes_dir)?;
        fs::create_dir_all(&grammars_dir)?;

        println!("Setting up ned runtime in {}...", runtime_dir.display());

        // Clone the repo to a temporary directory (shallow clone for speed)
        let temp_dir = std::env::temp_dir().join(format!("ned_runtime_{}", std::process::id()));
        println!("\nCloning runtime repository to {}...", temp_dir.display());
        let clone_result = Command::new("git")
            .args(["clone", "--depth", "1", "--branch", "main", RUNTIME_REPO, temp_dir.to_str().unwrap()])
            .output();

        let _ = clone_result.map_err(|e| io::Error::other(format!("Failed to run git clone: {e}")))?;

        // Check if clone succeeded
        if !temp_dir.join(RUNTIME_SUBDIR).is_dir() {
            // Try without --depth if shallow clone fails
            let _ = fs::remove_dir_all(&temp_dir);
            let clone_result = Command::new("git")
                .args(["clone", "--branch", "main", RUNTIME_REPO, temp_dir.to_str().unwrap()])
                .output();
            let _ = clone_result.map_err(|e| io::Error::other(format!("Failed to run git clone: {e}")))?;
        }

        let source_runtime = temp_dir.join(RUNTIME_SUBDIR);
        if !source_runtime.is_dir() {
            return Err(io::Error::other("runtime directory not found in cloned repository"));
        }

        // Copy themes
        println!("\nInstalling themes...");
        let source_themes = source_runtime.join("themes");
        let (theme_installed, theme_skipped) = Self::copy_dir_contents(&source_themes, &themes_dir, "toml", self.force)?;
        println!("  Themes: {theme_installed} installed, {theme_skipped} skipped");

        // Copy grammars
        println!("\nInstalling grammars...");
        let source_grammars = source_runtime.join("grammars");
        let (grammar_installed, grammar_skipped) = Self::copy_dir_contents(&source_grammars, &grammars_dir, "json", self.force)?;
        println!("  Grammars: {grammar_installed} installed, {grammar_skipped} skipped");

        // Copy languages.toml
        println!("\nInstalling languages.toml...");
        let source_languages = source_runtime.join("languages.toml");
        let dest_languages = runtime_dir.join("languages.toml");
        if source_languages.is_file() {
            if dest_languages.exists() && !self.force {
                println!("  languages.toml: skipped (already exists, use --force to overwrite)");
            } else {
                fs::copy(&source_languages, &dest_languages)?;
                println!("  languages.toml: installed");
            }
        } else {
            println!("  languages.toml: not found in repository, skipped");
        }

        // Cleanup temp directory
        let _ = fs::remove_dir_all(&temp_dir);

        println!("\nSetup complete! Run `ned --health` to verify.");
        Ok(())
    }

    /// Copies files with a specific extension from source to destination directory.
    fn copy_dir_contents(src: &Path, dest: &Path, extension: &str, force: bool) -> io::Result<(usize, usize)> {
        let mut installed = 0;
        let mut skipped = 0;

        if !src.is_dir() {
            return Ok((0, 0));
        }

        for entry in fs::read_dir(src)?.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|e| e == extension) {
                let file_name = path.file_name().unwrap();
                let target_path = dest.join(file_name);
                if target_path.exists() && !force {
                    skipped += 1;
                    continue;
                }
                fs::copy(&path, &target_path)?;
                installed += 1;
            }
        }

        Ok((installed, skipped))
    }
}

/// Parses a token into a path and an optional trailing `:line` number.
fn parse_file_and_line(s: &str) -> (PathBuf, Option<usize>) {
    if let Some((path_part, line_part)) = s.rsplit_once(':') {
        // Exclude single-letter Windows drive roots like C:
        let is_drive_letter =
            path_part.len() == 1 && path_part.chars().next().unwrap().is_ascii_alphabetic();
        if !is_drive_letter && !path_part.is_empty() {
            if let Ok(line_num) = line_part.parse::<usize>() {
                return (PathBuf::from(path_part), Some(line_num));
            }
        }
    }

    (PathBuf::from(s), None)
}

/// Counts theme and grammar files located inside the given runtime directory.
fn count_runtime_assets(dir: &Path) -> (usize, usize) {
    let mut themes = 0;
    let mut grammars = 0;

    let themes_dir = dir.join("themes");
    if let Ok(entries) = fs::read_dir(themes_dir) {
        for entry in entries.flatten() {
            if entry.path().extension().is_some_and(|e| e == "toml") {
                themes += 1;
            }
        }
    }

    let grammars_dir = dir.join("grammars");
    if let Ok(entries) = fs::read_dir(grammars_dir) {
        for entry in entries.flatten() {
            if entry.path().extension().is_some_and(|e| e == "json") {
                grammars += 1;
            }
        }
    }

    (themes, grammars)
}
