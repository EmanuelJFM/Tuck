//! Keep source formats explicit. Never treat an unknown file as text by default.
use std::path::Path;
use tree_sitter::Language;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Js,
    Ts,
    Tsx,
    Csharp,
    Vue,
    Php,
    Java,
    Python,
    Go,
    Rust,
    C,
    Cpp,
    Ruby,
    Text,
}

impl Format {
    pub fn detect(path: &Path) -> Option<Self> {
        use Format::*;
        if matches!(
            path.file_name()?.to_str()?,
            "Dockerfile"
                | "go.mod"
                | "go.work"
                | "rust-toolchain"
                | "Containerfile"
                | "Makefile"
                | "GNUmakefile"
                | "CMakeLists.txt"
                | "Rakefile"
                | "Gemfile"
                | "Vagrantfile"
                | "Jenkinsfile"
                | "Procfile"
                | "Justfile"
                | "Brewfile"
                | "Podfile"
                | "Gradlefile"
                | "BUILD"
                | "WORKSPACE"
        ) {
            return Some(Text);
        }
        let ext = path.extension()?.to_str()?;
        Some(match ext {
            "ts" | "cts" | "mts" => Ts,
            "tsx" => Tsx,
            "js" | "jsx" | "mjs" | "cjs" => Js,
            "cs" => Csharp,
            "vue" => Vue,
            "php" | "php3" | "php4" | "php5" | "php7" | "php8" | "phtml" => Php,
            "java" => Java,
            "py" | "pyi" | "pyw" => Python,
            "go" => Go,
            "rs" => Rust,
            "c" | "h" => C,
            "C" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "ipp" | "inl" | "tpp" => Cpp,
            "rb" | "rake" | "gemspec" => Ruby,
            // Source, templates, build definitions and documentation.
            "kt" | "kts" | "scala" | "sc" | "groovy" | "gradle" | "clj" | "cljs" | "cljc"
            | "dart" | "swift" | "m" | "mm" | "fs" | "fsi" | "fsx" | "vb" | "vbs" | "cshtml"
            | "razor" | "aspx" | "xaml" | "csproj" | "fsproj" | "vbproj" | "svelte" | "astro"
            | "html" | "htm" | "xhtml" | "css" | "scss" | "sass" | "less" | "styl" | "pcss"
            | "jsp" | "ejs" | "erb" | "pug" | "hbs" | "mustache" | "twig" | "jinja" | "jinja2"
            | "j2" | "liquid" | "haml" | "heex" | "ex" | "exs" | "erl" | "hrl" | "lua" | "luau"
            | "pl" | "pm" | "r" | "R" | "rmd" | "Rmd" | "jl" | "nim" | "zig" | "ziggy" | "v"
            | "sv" | "vhd" | "vhdl" | "asm" | "s" | "S" | "d" | "cu" | "cuh" | "f" | "f90"
            | "f95" | "pas" | "sol" | "move" | "gd" | "glsl" | "hlsl" | "wgsl" | "vert"
            | "frag" | "hs" | "lhs" | "elm" | "ml" | "mli" | "re" | "res" | "lisp" | "el"
            | "scm" | "rkt" | "cr" | "cob" | "tcl" | "coffee" | "hx" | "wat" | "sh" | "bash"
            | "zsh" | "fish" | "ps1" | "psm1" | "bat" | "cmd" | "nu" | "sql" | "psql"
            | "graphql" | "gql" | "prisma" | "proto" | "thrift" | "avsc" | "json" | "jsonc"
            | "json5" | "xml" | "toml" | "yaml" | "yml" | "xsd" | "xsl" | "tf" | "hcl"
            | "bicep" | "nix" | "cmake" | "mk" | "bzl" | "bazel" | "dockerfile" | "md" | "mdx"
            | "rst" | "adoc" | "tex" | "typ" => Text,
            _ => return None,
        })
    }

    pub fn grammar(self) -> Option<Language> {
        use Format::*;
        Some(
            match self {
                Js => tree_sitter_javascript::LANGUAGE,
                Ts => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
                Tsx => tree_sitter_typescript::LANGUAGE_TSX,
                Csharp => tree_sitter_c_sharp::LANGUAGE,
                Vue => tree_sitter_html::LANGUAGE,
                Php => tree_sitter_php::LANGUAGE_PHP,
                Java => tree_sitter_java::LANGUAGE,
                Python => tree_sitter_python::LANGUAGE,
                Go => tree_sitter_go::LANGUAGE,
                Rust => tree_sitter_rust::LANGUAGE,
                C => tree_sitter_c::LANGUAGE,
                Cpp => tree_sitter_cpp::LANGUAGE,
                Ruby => tree_sitter_ruby::LANGUAGE,
                Text => return None,
            }
            .into(),
        )
    }
}
