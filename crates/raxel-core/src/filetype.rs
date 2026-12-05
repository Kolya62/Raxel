// SPDX-License-Identifier: GPL-3.0-or-later

//! File type detection by extension.

use raxel_vfs::split_ext;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    Folder,
    Image,
    Audio,
    Video,
    Text,
    Document,
    Spreadsheet,
    Presentation,
    Pdf,
    Archive,
    Apk,
    Code,
    Ebook,
    Font,
    Other,
}

/// Coarse media category used by the home screen and storage analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Images,
    Audio,
    Video,
    Documents,
    Archives,
    Apps,
    Other,
}

impl FileKind {
    pub fn category(self) -> Category {
        match self {
            FileKind::Image => Category::Images,
            FileKind::Audio => Category::Audio,
            FileKind::Video => Category::Video,
            FileKind::Text
            | FileKind::Document
            | FileKind::Spreadsheet
            | FileKind::Presentation
            | FileKind::Pdf
            | FileKind::Ebook => Category::Documents,
            FileKind::Archive => Category::Archives,
            FileKind::Apk => Category::Apps,
            _ => Category::Other,
        }
    }

    pub fn is_media(self) -> bool {
        matches!(self, FileKind::Image | FileKind::Audio | FileKind::Video)
    }
}

pub fn extension(name: &str) -> Option<String> {
    split_ext(name).1.map(|e| e.to_ascii_lowercase())
}

pub fn kind_of(name: &str, is_dir: bool) -> FileKind {
    if is_dir {
        return FileKind::Folder;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tar.xz") || lower.ends_with(".tar.bz2") || lower.ends_with(".tar.zst") {
        return FileKind::Archive;
    }
    // Extension-less well-known files.
    if matches!(lower.as_str(), "makefile" | "dockerfile" | "cmakelists.txt" | "build" | "workspace" | "gemfile" | "rakefile" | "procfile" | "vagrantfile" | "jenkinsfile") {
        return FileKind::Code;
    }
    if matches!(lower.as_str(), "readme" | "license" | "copying" | "authors" | "changelog" | "notice" | "todo") {
        return FileKind::Text;
    }
    match extension(name).as_deref() {
        Some(e) => kind_of_ext(e),
        None => FileKind::Other,
    }
}

pub fn kind_of_ext(ext: &str) -> FileKind {
    match ext {
        // Images, including camera RAW and layered formats.
        "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "apng" | "gif" | "bmp" | "dib" | "webp" | "heic" | "heif"
        | "avif" | "jxl" | "tif" | "tiff" | "ico" | "cur" | "svg" | "svgz" | "psd" | "xcf" | "tga" | "dds"
        | "exr" | "hdr" | "pcx" | "ppm" | "pgm" | "pbm" | "pnm" | "qoi" | "dng" | "raw" | "cr2" | "cr3"
        | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "orf" | "rw2" | "raf" | "pef" | "srw" | "x3f"
        | "3fr" | "kdc" | "mrw" | "erf" => FileKind::Image,
        "mp3" | "mp2" | "mpa" | "ogg" | "oga" | "opus" | "spx" | "flac" | "m4a" | "m4b" | "m4p" | "m4r"
        | "aac" | "wav" | "wave" | "wma" | "amr" | "awb" | "mid" | "midi" | "kar" | "ape" | "alac"
        | "aiff" | "aif" | "aifc" | "wv" | "mka" | "mpc" | "ac3" | "eac3" | "dts" | "dsf" | "dff" | "tta"
        | "au" | "snd" | "caf" | "xm" | "mod" | "s3m" | "it" | "3ga" | "qcp" => FileKind::Audio,
        "mp4" | "m4v" | "mkv" | "webm" | "avi" | "mov" | "qt" | "3gp" | "3g2" | "flv" | "f4v" | "wmv"
        | "asf" | "mpeg" | "mpg" | "mpe" | "m1v" | "m2v" | "ts" | "m2ts" | "mts" | "vob" | "ogv" | "rm"
        | "rmvb" | "divx" | "xvid" | "mxf" | "dv" | "y4m" | "h264" | "h265" | "hevc" => FileKind::Video,
        "txt" | "text" | "log" | "md" | "markdown" | "rst" | "adoc" | "asciidoc" | "org" | "tex" | "ltx"
        | "bib" | "csv" | "tsv" | "srt" | "vtt" | "ass" | "ssa" | "sub" | "lrc" | "nfo" | "diz" | "me"
        | "readme" | "license" | "changelog" | "1st" | "rtx" => FileKind::Text,
        "doc" | "docx" | "docm" | "dot" | "dotx" | "odt" | "ott" | "fodt" | "rtf" | "pages" | "wpd"
        | "wps" | "abw" | "hwp" | "odg" | "vsd" | "vsdx" | "pub" => FileKind::Document,
        "xls" | "xlsx" | "xlsm" | "xlsb" | "xlt" | "xltx" | "ods" | "ots" | "fods" | "numbers" => FileKind::Spreadsheet,
        "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "pot" | "potx" | "odp" | "otp" | "key" => FileKind::Presentation,
        "pdf" | "xps" | "oxps" => FileKind::Pdf,
        "zip" | "zipx" | "rar" | "7z" | "tar" | "gz" | "tgz" | "xz" | "txz" | "bz2" | "tbz" | "tbz2" | "zst"
        | "tzst" | "lz4" | "lz" | "lzma" | "tlz" | "z" | "cab" | "arj" | "lha" | "lzh" | "cpio" | "iso" | "img"
        | "dmg" | "wim" | "jar" | "war" | "ear" | "deb" | "rpm" | "obb" | "001" => FileKind::Archive,
        _ if is_volume_ext(ext) => FileKind::Archive,
        "apk" | "apks" | "xapk" | "apkm" | "aab" => FileKind::Apk,
        // Source code, scripts, markup and configuration.
        "c" | "h" | "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "inl" | "ipp" | "m" | "mm"
        | "rs" | "go" | "java" | "kt" | "kts" | "scala" | "sc" | "groovy" | "gradle" | "clj" | "cljs" | "edn"
        | "cs" | "csx" | "fs" | "fsx" | "vb" | "swift" | "dart" | "zig" | "nim" | "v" | "d" | "odin"
        | "jai" | "hx" | "cr" | "ex" | "exs" | "erl" | "hrl" | "elm" | "hs" | "lhs" | "ml" | "mli" | "re"
        | "rei" | "purs" | "idr" | "agda" | "lean" | "f" | "for" | "f77" | "f90" | "f95" | "f03" | "cob"
        | "cbl" | "pas" | "pp" | "dpr" | "ada" | "adb" | "ads" | "asm" | "s" | "nasm" | "inc" | "a51"
        | "py" | "pyw" | "pyi" | "pyx" | "ipynb" | "rb" | "erb" | "rake" | "gemspec" | "php" | "phtml"
        | "pl" | "pm" | "t" | "lua" | "tcl" | "r" | "rmd" | "jl" | "sh" | "bash" | "zsh" | "fish" | "ksh"
        | "csh" | "ps1" | "psm1" | "bat" | "cmd" | "vbs" | "awk" | "sed" | "js" | "mjs" | "cjs" | "jsx"
        | "tsx" | "coffee" | "vue" | "svelte" | "astro" | "html" | "htm" | "xhtml"
        | "css" | "scss" | "sass" | "less" | "styl" | "xml" | "xsl" | "xslt" | "xsd" | "dtd" | "json"
        | "jsonc" | "json5" | "geojson" | "ndjson" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "config"
        | "properties" | "env" | "editorconfig" | "gitignore" | "gitattributes" | "dockerfile"
        | "containerfile" | "makefile" | "mk" | "cmake" | "ninja" | "bazel" | "bzl" | "nix" | "sql"
        | "psql" | "graphql" | "gql" | "proto" | "thrift" | "avsc" | "glsl" | "vert" | "frag" | "hlsl"
        | "wgsl" | "metal" | "cu" | "cuh" | "cl" | "sol" | "move" | "cairo" | "tf" | "hcl" | "lock" | "patch"
        | "diff" | "ld" | "lds" | "smali" | "aidl" | "rc" | "def" | "reg" | "plist" | "manifest" | "mdx" => {
            FileKind::Code
        }
        "epub" | "fb2" | "fbz" | "mobi" | "azw" | "azw3" | "kfx" | "djvu" | "djv" | "cbz" | "cbr" | "cb7"
        | "chm" | "lit" => FileKind::Ebook,
        "ttf" | "otf" | "ttc" | "otc" | "woff" | "woff2" | "eot" | "pfb" | "pfm" | "fon" | "fnt" => FileKind::Font,
        _ => FileKind::Other,
    }
}

/// Numbered volume extensions: `.r00`, `.z01`, `.002`, …
pub fn is_volume_ext(ext: &str) -> bool {
    let b = ext.as_bytes();
    match b {
        [b'r' | b'z', d1, d2] => d1.is_ascii_digit() && d2.is_ascii_digit(),
        [d1, d2, d3] => d1.is_ascii_digit() && d2.is_ascii_digit() && d3.is_ascii_digit(),
        _ => false,
    }
}

/// Fallback MIME table, used when the platform has no answer.
pub fn mime_guess(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "3gp" => "video/3gpp",
        "txt" | "log" | "ini" | "cfg" | "conf" | "md" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "text/xml",
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "xz" => "application/x-xz",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "apk" => "application/vnd.android.package-archive",
        "epub" => "application/epub+zip",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind_of("Photo.JPG", false), FileKind::Image);
        assert_eq!(kind_of("a.tar.gz", false), FileKind::Archive);
        assert_eq!(kind_of("music", true), FileKind::Folder);
        assert_eq!(kind_of(".nomedia", false), FileKind::Other);
        assert_eq!(FileKind::Pdf.category(), Category::Documents);
        for code in ["a.cpp", "a.c", "a.rs", "a.asm", "a.php", "a.js", "a.kt", "a.py", "Makefile", "a.yaml"] {
            assert_eq!(kind_of(code, false), FileKind::Code, "{code}");
        }
        assert_eq!(kind_of("video.ts", false), FileKind::Video);
        assert_eq!(kind_of("film.part2.rar", false), FileKind::Archive);
        assert_eq!(kind_of("backup.z01", false), FileKind::Archive);
        assert_eq!(kind_of("data.7z.002", false), FileKind::Archive);
        assert_eq!(kind_of("IMG.CR3", false), FileKind::Image);
    }
}
