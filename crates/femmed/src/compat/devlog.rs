//! The devlog (`docs/devlog.md`) as a page of FEMME's web address, `/devlog`: public like the
//! sign-in page, since it says nothing the public repository does not. The page is made from
//! the markdown file the binary was built with, so it never trails the docs.

const MD: &str = include_str!("../../../../docs/devlog.md");

/// Everything before the devlog's own text, in the look of the sign-in page.
const HEAD: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>FEMME devlog</title>
<link rel="icon" href="/logo.svg">
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Kaushan+Script&family=Schibsted+Grotesk:wght@400;700&family=VT323&family=JetBrains+Mono&display=swap">
<style>
  :root { --desk: #F386A1; --paper: #FEFEFE; --panel: #E5E5E5; --ink: #1E1E1E; --muted: #5c5c5c; --hover: #D45BB6; --neon: #FF4FB4;
          --pixel: VT323, ui-monospace, monospace; --mono: "JetBrains Mono", ui-monospace, monospace; color-scheme: light; }
  * { box-sizing: border-box; }
  ::selection { background: var(--hover); color: var(--ink); }
  body { margin: 0; padding: 16px; color: var(--ink); font: 16px/1.55 "Schibsted Grotesk", system-ui, sans-serif; letter-spacing: .01em;
         background: var(--desk) url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='6' height='6'%3E%3Crect x='2' y='2' width='1' height='1' fill='%231e1e1e'/%3E%3C/svg%3E"); }
  main { max-width: 760px; margin: 0 auto 32px; background: var(--paper); border: 1.2px solid var(--ink); box-shadow: 3px 3px 0 rgba(0, 0, 0, .4); }
  header { display: flex; align-items: center; gap: 10px; padding: 10px 16px; border-bottom: 1.2px solid var(--ink); }
  header img { width: 34px; height: 34px; }
  header b { font: 400 32px/1.1 "Kaushan Script", cursive; color: var(--neon); text-shadow: 2px 2px 0 var(--ink); letter-spacing: .03em; }
  header a { margin-left: auto; font: 20px/1 var(--pixel); color: var(--ink); }
  article { padding: 8px 20px 28px; overflow-wrap: anywhere; }
  h1 { font: 34px/1.1 var(--pixel); margin: 16px 0 8px; }
  h2 { font: 28px/1.15 var(--pixel); margin: 28px 0 0; padding: 6px 10px; background: var(--ink); color: var(--paper); }
  h2 + p { margin: 6px 0 0; font: 13px/1.4 var(--mono); color: var(--muted); }
  h3 { font: 22px/1 var(--pixel); margin: 18px 0 6px; }
  p { margin: 10px 0; }
  ul { margin: 0; padding-left: 20px; }
  li { margin: 6px 0; }
  code { font: 14px var(--mono); background: var(--panel); padding: 1px 4px; }
  hr { border: 0; border-top: 1.2px dashed var(--ink); margin: 24px 0 0; }
  a:hover { color: var(--hover); }
  :focus-visible { outline: 2px solid var(--ink); outline-offset: 2px; }
</style>
</head>
<body>
<main>
<header><img src="/logo.svg" alt=""><b>FEMME</b><a href="/">open FEMME</a></header>
<article>
"#;

const FOOT: &str = "</article>\n</main>\n</body>\n</html>\n";

/// The devlog page.
pub(super) fn page() -> String {
    format!("{HEAD}{}{FOOT}", body(MD))
}

/// `s` safe as HTML text.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A line's text as HTML: escaped, with `` `code` `` and `**bold**` (which may hold code).
fn inline(s: &str) -> String {
    let mut out = String::new();
    let mut bold = false;
    for (i, part) in s.split('`').enumerate() {
        if i % 2 == 1 {
            out += &format!("<code>{}</code>", escape(part));
            continue;
        }
        for (j, text) in part.split("**").enumerate() {
            if j > 0 {
                bold = !bold;
                out += if bold { "<b>" } else { "</b>" };
            }
            out += &escape(text);
        }
    }
    out
}

/// The devlog's markdown as HTML. It reads what that file uses and no more: `#` and `##`
/// headings, `---`, lists of `- ` items (a line that does not start one goes on with the item
/// before it), paragraphs, and a paragraph that is one bold phrase as a small heading.
// ponytail: not a markdown reader (no links, nested lists, tables or code blocks); the desktop's
// pulldown-cmark when the devlog needs one of them
fn body(md: &str) -> String {
    let mut out = String::new();
    let mut block: Vec<&str> = Vec::new();
    for line in md.lines().chain([""]) {
        if !line.trim().is_empty() {
            block.push(line);
            continue;
        }
        let Some(first) = block.first().copied() else {
            continue;
        };
        let text = block.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ");
        if let Some(t) = first.strip_prefix("## ") {
            out += &format!("<h2>{}</h2>\n", inline(t));
        } else if let Some(t) = first.strip_prefix("# ") {
            out += &format!("<h1>{}</h1>\n", inline(t));
        } else if first.trim() == "---" {
            out += "<hr>\n";
        } else if first.starts_with("- ") {
            let mut items: Vec<String> = Vec::new();
            for l in &block {
                match (l.strip_prefix("- "), items.last_mut()) {
                    (Some(start), _) => items.push(start.trim().to_owned()),
                    (None, Some(last)) => {
                        last.push(' ');
                        last.push_str(l.trim());
                    }
                    (None, None) => {}
                }
            }
            out += "<ul>\n";
            for i in items {
                out += &format!("<li>{}</li>\n", inline(&i));
            }
            out += "</ul>\n";
        } else if let Some(t) = text
            .strip_prefix("**")
            .and_then(|t| t.strip_suffix("**"))
            .filter(|t| !t.contains("**"))
        {
            out += &format!("<h3>{}</h3>\n", escape(t));
        } else {
            out += &format!("<p>{}</p>\n", inline(&text));
        }
        block.clear();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_devlogs_markdown_becomes_headings_lists_and_paragraphs() {
        let md = "# Devlog\n\nWhat changed,\nnewest first.\n\n---\n\n## 0.7 · Keys\n\n16 December\n\n\
                  **Major**\n\n- **A vault.** Use `run NAME -- <command>`\n  by name.\n- Mail & more.\n";
        assert_eq!(
            body(md),
            "<h1>Devlog</h1>\n<p>What changed, newest first.</p>\n<hr>\n<h2>0.7 · Keys</h2>\n\
             <p>16 December</p>\n<h3>Major</h3>\n<ul>\n\
             <li><b>A vault.</b> Use <code>run NAME -- &lt;command&gt;</code> by name.</li>\n\
             <li>Mail &amp; more.</li>\n</ul>\n"
        );
        assert_eq!(
            inline("**Any `/model` and menu.** The `x` **is** new"),
            "<b>Any <code>/model</code> and menu.</b> The <code>x</code> <b>is</b> new"
        );
    }

    /// The real file: every version is a heading, and nothing of the markdown shows through.
    #[test]
    fn the_page_holds_every_version_of_the_real_devlog() {
        let page = page();
        let versions = MD.lines().filter(|l| l.starts_with("## ")).count();
        assert!(versions >= 7, "{versions}");
        assert_eq!(page.matches("<h2>").count(), versions);
        assert_eq!(page.matches("<h3>Major</h3>").count(), versions);
        assert_eq!(page.matches("<h3>Minor</h3>").count(), versions);
        let text = &page[page.find("<article>").unwrap()..];
        assert!(
            !text.contains("**") && !text.contains('`'),
            "markdown left in the page"
        );
        assert!(!text.contains("\n- "), "a list item left as text");
        assert_eq!(text.matches("<b>").count(), text.matches("</b>").count());
    }
}
