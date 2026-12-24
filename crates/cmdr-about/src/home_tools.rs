//! The well-known folders a tool keeps directly in the home folder (`~/.cargo`,
//! `~/.npm`, `~/.ssh`), and what each holds.
//!
//! Every row is a claim Cmdr makes about someone's files, so each one is sourced
//! from the tool's own docs (the URL beside it) and says what the folder holds,
//! most painful first. A folder that mixes keys or settings with a cache says so:
//! ❌ never call such a folder a cache. Matched by exact name, directly under the
//! home folder only: a `.cargo` inside a project is that project's config, and
//! what sits inside `~/.cargo` is a part of it the table doesn't describe.

use serde::{Deserialize, Serialize};

/// A tool known by the folder it keeps directly in the home folder. A token: the
/// card words its name and what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HomeTool {
    /// Cargo, Rust's package manager: `~/.cargo`.
    Cargo,
    /// rustup, Rust's toolchain installer: `~/.rustup`.
    Rustup,
    /// npm, Node.js's package manager: `~/.npm`.
    Npm,
    /// nvm, a Node.js version manager: `~/.nvm`.
    Nvm,
    /// Bun, a JavaScript runtime and package manager: `~/.bun`.
    Bun,
    /// Docker's command-line tool: `~/.docker`.
    Docker,
    /// kubectl, Kubernetes' command-line tool: `~/.kube`.
    Kubectl,
    /// The AWS command-line tool: `~/.aws`.
    AwsCli,
    /// SSH: `~/.ssh`.
    Ssh,
    /// GnuPG: `~/.gnupg`.
    GnuPg,
    /// Gradle, a build tool: `~/.gradle`.
    Gradle,
    /// Maven, a build tool: `~/.m2`.
    Maven,
    /// SDKMAN!, a manager for Java and other SDKs: `~/.sdkman`.
    Sdkman,
    /// pyenv, a Python version manager: `~/.pyenv`.
    Pyenv,
    /// rbenv, a Ruby version manager: `~/.rbenv`.
    Rbenv,
    /// NuGet, .NET's package manager: `~/.nuget`.
    NuGet,
    /// .NET's command-line tools: `~/.dotnet`.
    DotNet,
    /// pub, Dart's package manager: `~/.pub-cache`.
    Pub,
    /// Visual Studio Code's extensions: `~/.vscode`.
    VsCode,
    /// Oh My Zsh, a Zsh setup: `~/.oh-my-zsh`.
    OhMyZsh,
    /// Ollama, for running AI models on this computer: `~/.ollama`.
    Ollama,
}

/// One kind of thing a tool keeps in its folder, declared most painful to lose
/// first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Holds {
    /// Keys or sign-ins: a key kept nowhere else is gone for good.
    Keys,
    /// Its settings, which someone may have written by hand.
    Settings,
    /// What the tool installed (toolchains, packages, programs, models).
    Installs,
    /// A cache the tool downloads or builds again.
    Cache,
}

struct ToolFolder {
    name: &'static str,
    tool: HomeTool,
    holds: &'static [Holds],
}

use Holds::{Cache, Installs, Keys, Settings};

/// The table. Each row's source is the tool's own docs, read 2026-12-02.
const TOOL_FOLDERS: [ToolFolder; 21] = [
    // https://doc.rust-lang.org/cargo/guide/cargo-home.html: `bin` (what
    // `cargo install` and rustup installed), `config.toml`, `credentials.toml`
    // ("private login credentials from `cargo login`"), and the `registry` and
    // `git` download caches.
    row(".cargo", HomeTool::Cargo, &[Keys, Settings, Installs, Cache]),
    // https://rust-lang.github.io/rustup/installation/index.html: "storing
    // installed toolchains and configuration options".
    row(".rustup", HomeTool::Rustup, &[Settings, Installs]),
    // https://docs.npmjs.com/cli/v11/configuring-npm/folders: "Cache files are
    // stored in `~/.npm` on Posix". Its settings are the `~/.npmrc` file.
    row(".npm", HomeTool::Npm, &[Cache]),
    // https://github.com/nvm-sh/nvm (README): installs into `~/.nvm`, each Node
    // version with its global packages in `~/.nvm/versions/node/<version>`.
    row(".nvm", HomeTool::Nvm, &[Installs]),
    // https://bun.com/docs/runtime/bunfig: `~/.bun/install/cache` (the cache),
    // `~/.bun/install/global` and `~/.bun/bin` (global packages).
    row(".bun", HomeTool::Bun, &[Installs, Cache]),
    // https://docs.docker.com/reference/cli/docker/ (its configuration files live
    // in `~/.docker`) and https://docs.docker.com/reference/cli/docker/login/
    // (without a credential store, `docker login` keeps credentials in
    // `config.json`). Docker Desktop's images and containers live elsewhere.
    row(".docker", HomeTool::Docker, &[Keys, Settings]),
    // https://kubernetes.io/docs/concepts/configuration/organize-cluster-access-kubeconfig/:
    // `~/.kube/config` holds "clusters, users, namespaces, and authentication
    // mechanisms".
    row(".kube", HomeTool::Kubectl, &[Keys, Settings]),
    // https://docs.aws.amazon.com/cli/latest/userguide/cli-configure-files.html:
    // "sensitive credential information" in `credentials`, settings in `config`.
    row(".aws", HomeTool::AwsCli, &[Keys, Settings]),
    // https://man.openbsd.org/ssh#FILES: "the default location for all
    // user-specific configuration and authentication information": private keys,
    // `known_hosts`, `config`, and `authorized_keys`.
    row(".ssh", HomeTool::Ssh, &[Keys, Settings]),
    // https://www.gnupg.org/documentation/manuals/gnupg/GPG-Configuration-Options.html:
    // the home directory defaults to `~/.gnupg`, and "all secret keys are stored
    // in the `private-keys-v1.d` directory below" it.
    row(".gnupg", HomeTool::GnuPg, &[Keys, Settings]),
    // https://docs.gradle.org/current/userguide/directory_layout.html: "global
    // configuration properties, initialization scripts, caches, and log files";
    // the caches "are recreated on first use".
    row(".gradle", HomeTool::Gradle, &[Settings, Cache]),
    // https://maven.apache.org/settings.html: `~/.m2/settings.xml` (where a
    // server's `username` and `password` belong) and the local repository
    // `~/.m2/repository`, which Maven downloads again.
    row(".m2", HomeTool::Maven, &[Keys, Settings, Cache]),
    // https://sdkman.io/install: uninstalling SDKMAN! is removing `~/.sdkman`,
    // which holds it and every SDK it installed.
    row(".sdkman", HomeTool::Sdkman, &[Installs]),
    // https://github.com/pyenv/pyenv (README): "Each Python version is installed
    // into its own directory under `$(pyenv root)/versions`".
    row(".pyenv", HomeTool::Pyenv, &[Installs]),
    // https://github.com/rbenv/rbenv (README): Ruby versions "installed under
    // `~/.rbenv/versions/`".
    row(".rbenv", HomeTool::Rbenv, &[Installs]),
    // https://learn.microsoft.com/en-us/nuget/consume-packages/managing-the-global-packages-and-cache-folders:
    // `~/.nuget/packages`; after clearing it "you will need to restore your
    // projects again to redownload all required packages".
    row(".nuget", HomeTool::NuGet, &[Cache]),
    // https://learn.microsoft.com/en-us/dotnet/core/tools/global-tools: global
    // tools install to `$HOME/.dotnet/tools`.
    row(".dotnet", HomeTool::DotNet, &[Installs]),
    // https://dart.dev/tools/pub/glossary (the system cache, `~/.pub-cache`) and
    // https://dart.dev/tools/pub/cmd/pub-global (globally activated packages'
    // programs in `~/.pub-cache/bin`).
    row(".pub-cache", HomeTool::Pub, &[Installs, Cache]),
    // https://code.visualstudio.com/docs/configure/extensions/extension-marketplace:
    // extensions install to `~/.vscode/extensions` on macOS and Linux. Its
    // settings live in the app's own data folder.
    row(".vscode", HomeTool::VsCode, &[Installs]),
    // https://github.com/ohmyzsh/ohmyzsh (README): installs to `~/.oh-my-zsh`, and
    // the person's own overrides go in its `custom/` folder.
    row(".oh-my-zsh", HomeTool::OhMyZsh, &[Settings, Installs]),
    // https://github.com/ollama/ollama/blob/main/docs/faq.mdx: models in
    // `~/.ollama/models` on macOS, and the key it signs in to ollama.com with
    // (`id_ed25519`) in `~/.ollama`.
    row(".ollama", HomeTool::Ollama, &[Keys, Installs]),
];

const fn row(name: &'static str, tool: HomeTool, holds: &'static [Holds]) -> ToolFolder {
    ToolFolder { name, tool, holds }
}

/// The tool whose folder sits directly in the home folder under exactly `name`.
pub(crate) fn tool_folder(name: &str) -> Option<HomeTool> {
    TOOL_FOLDERS.iter().find(|row| row.name == name).map(|row| row.tool)
}

impl HomeTool {
    /// What the tool keeps in its folder, most painful to lose first.
    pub(crate) fn holds(self) -> &'static [Holds] {
        TOOL_FOLDERS
            .iter()
            .find(|row| row.tool == self)
            .map_or(&[], |row| row.holds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every tool has exactly one row, and every row names what it holds, most
    /// painful first, each once.
    #[test]
    fn every_tool_has_one_sourced_row_in_order() {
        for row in &TOOL_FOLDERS {
            // An exhaustive match, so a new tool has to be listed here.
            match row.tool {
                HomeTool::Cargo
                | HomeTool::Rustup
                | HomeTool::Npm
                | HomeTool::Nvm
                | HomeTool::Bun
                | HomeTool::Docker
                | HomeTool::Kubectl
                | HomeTool::AwsCli
                | HomeTool::Ssh
                | HomeTool::GnuPg
                | HomeTool::Gradle
                | HomeTool::Maven
                | HomeTool::Sdkman
                | HomeTool::Pyenv
                | HomeTool::Rbenv
                | HomeTool::NuGet
                | HomeTool::DotNet
                | HomeTool::Pub
                | HomeTool::VsCode
                | HomeTool::OhMyZsh
                | HomeTool::Ollama => {}
            }
            let rows = TOOL_FOLDERS.iter().filter(|other| other.tool == row.tool).count();
            assert_eq!(rows, 1, "{:?} has one row", row.tool);
            let names = TOOL_FOLDERS.iter().filter(|other| other.name == row.name).count();
            assert_eq!(names, 1, "{} has one row", row.name);
            assert!(row.name.starts_with('.') && !row.name.contains('/'), "{}", row.name);
            assert!(!row.holds.is_empty(), "{:?} says what it holds", row.tool);
            assert!(row.holds.windows(2).all(|pair| pair[0] < pair[1]), "{:?}", row.tool);
        }
        // Every tool the match above lists has a row of its own.
        for tool in [
            HomeTool::Cargo,
            HomeTool::Rustup,
            HomeTool::Npm,
            HomeTool::Nvm,
            HomeTool::Bun,
            HomeTool::Docker,
            HomeTool::Kubectl,
            HomeTool::AwsCli,
            HomeTool::Ssh,
            HomeTool::GnuPg,
            HomeTool::Gradle,
            HomeTool::Maven,
            HomeTool::Sdkman,
            HomeTool::Pyenv,
            HomeTool::Rbenv,
            HomeTool::NuGet,
            HomeTool::DotNet,
            HomeTool::Pub,
            HomeTool::VsCode,
            HomeTool::OhMyZsh,
            HomeTool::Ollama,
        ] {
            assert!(!tool.holds().is_empty(), "{tool:?} has a row");
        }
    }

    /// A folder that keeps keys or sign-ins is never only a cache. Regression
    /// anchor for the rule: `~/.docker`, `~/.aws`, and `~/.ssh` hold credentials.
    #[test]
    fn a_folder_with_keys_says_so() {
        for tool in [HomeTool::Docker, HomeTool::AwsCli, HomeTool::Ssh, HomeTool::Kubectl] {
            assert_eq!(tool.holds().first(), Some(&Keys), "{tool:?}");
            assert!(!tool.holds().contains(&Cache), "{tool:?}");
        }
    }
}
