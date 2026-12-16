//! The `adlc-visual-diff` pull request artifact (contract §6, "`pull-request`: artifacts").
//!
//! The core renders one self-contained HTML page from the run's `visual-check` statement:
//! each shot that is not `same`, with its outcome, changed pixels and masks, and its base and
//! head images to compare with a slider, side by side or as an overlay. The core reads the
//! images only from the run's evidence ref, checks each digest, and inlines them as `data:`
//! URIs, so the page loads nothing from outside.
use super::run_report::escape;
use adlc_evidence::visual::{self, Shot, ShotOutcome, VisualEvidence};
use std::fmt::Write as _;
use std::path::Path;

/// The artifact name.
pub(crate) const NAME: &str = "adlc-visual-diff";
/// The most bytes of PNG files that one page inlines. Base64 makes the page about a third
/// larger.
pub(crate) const MAX_INLINE_BYTES: usize = 3 * 1024 * 1024;

/// One shot of the page.
#[derive(Debug, Clone)]
pub(crate) struct PageShot {
    pub name: String,
    pub outcome: ShotOutcome,
    pub changed_pixels: Option<u64>,
    /// The first base and head image, when the page inlines them.
    pub base: Option<Vec<u8>>,
    pub head: Option<Vec<u8>>,
    /// The evidence links of the first base and head image, when the record has links.
    pub links: (Option<String>, Option<String>),
    /// Whether the byte budget dropped the images of this shot.
    pub dropped: bool,
}

/// The data of one page.
#[derive(Debug, Clone, Default)]
pub(crate) struct VisualPage {
    pub rung: String,
    pub retakes: u8,
    pub tolerance: (u64, u8),
    /// The masks of each shot, as `(shot, x, y, width, height)`.
    pub masks: Vec<(String, u32, u32, u32, u32)>,
    pub shots: Vec<PageShot>,
    /// How many shots are `same`.
    pub same: usize,
    /// The run's readable handle, such as `ABC-12`. The page title starts with it.
    pub handle: Option<String>,
}

/// The order of shots on the page: findings first, then flaky shots, each by name.
fn rank(outcome: ShotOutcome) -> u8 {
    match outcome {
        ShotOutcome::Changed => 0,
        ShotOutcome::Added => 1,
        ShotOutcome::Removed => 2,
        ShotOutcome::Flaky => 3,
        ShotOutcome::Same => 4,
    }
}

impl VisualPage {
    /// The page of the run's `visual-check` statement, or `None` when the run has none or
    /// every shot is `same`. `image` reads the bytes of one digest.
    pub(crate) fn build(
        record: &VisualEvidence,
        masks: impl Fn(&str) -> Vec<visual::Mask>,
        image: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> Option<Self> {
        let mut shots: Vec<&Shot> = record
            .shots
            .iter()
            .filter(|shot| shot.outcome != ShotOutcome::Same)
            .collect();
        if shots.is_empty() {
            return None;
        }
        shots.sort_by(|a, b| {
            rank(a.outcome)
                .cmp(&rank(b.outcome))
                .then(a.name.cmp(&b.name))
        });
        let mut budget = MAX_INLINE_BYTES;
        let mut page = Self {
            rung: record.rung.clone(),
            retakes: record.retakes,
            tolerance: (record.tolerance.pixels, record.tolerance.channel),
            same: record.shots.len() - shots.len(),
            ..Self::default()
        };
        for shot in shots {
            let base = shot.base.first().and_then(|digest| image(digest));
            let head = shot.head.first().and_then(|digest| image(digest));
            let size = base.as_ref().map_or(0, Vec::len) + head.as_ref().map_or(0, Vec::len);
            let fits = size <= budget;
            if fits {
                budget -= size;
            }
            for mask in masks(&shot.name) {
                page.masks
                    .push((shot.name.clone(), mask.x, mask.y, mask.width, mask.height));
            }
            page.shots.push(PageShot {
                name: shot.name.clone(),
                outcome: shot.outcome,
                changed_pixels: shot.changed_pixels,
                base: base.filter(|_| fits),
                head: head.filter(|_| fits),
                links: record.shot_links(shot),
                dropped: !fits,
            });
        }
        Some(page)
    }

    /// Read the page of the run `run`: its `visual-check` statement, the record on the
    /// evidence ref, and each image by digest. The masks come from the run base's settings.
    pub(crate) fn read(top: &Path, dir: &Path, run: &str) -> Option<Self> {
        let record = adlc_evidence::read_chain(top, run)
            .ok()?
            .into_iter()
            .filter_map(|(_, bytes)| {
                serde_json::from_slice::<adlc_evidence::Statement>(&bytes).ok()
            })
            .filter(|statement| statement.predicate.step == visual::VISUAL_EVIDENCE)
            .find_map(|statement| {
                let entry = statement
                    .predicate
                    .evidence
                    .iter()
                    .find(|entry| entry.name == visual::VISUAL_EVIDENCE)?
                    .clone();
                let bytes = adlc_evidence::read_evidence(top, run, &entry).ok()??;
                serde_json::from_slice::<VisualEvidence>(&bytes)
                    .ok()
                    .filter(|record| record.shape_problem().is_none())
            })?;
        let settings = adlc_packs::changes::base(dir)
            .ok()
            .and_then(|base| adlc_packs::visual_check::at_base(top, &base).ok().flatten())
            .map(|(settings, _)| settings);
        Self::build(
            &record,
            |name| {
                settings
                    .as_ref()
                    .map(|s| s.masks_for(name))
                    .unwrap_or_default()
            },
            |digest| {
                let entry = adlc_evidence::EvidenceRef {
                    name: "screenshot".into(),
                    digest: digest.into(),
                };
                adlc_evidence::read_evidence(top, run, &entry)
                    .ok()
                    .flatten()
                    .filter(|bytes| visual::decode_png(bytes).is_ok())
            },
        )
        .map(|page| Self {
            handle: crate::state::readable_handle_in_dir(dir, run),
            ..page
        })
    }

    /// The page as one self-contained HTML document.
    pub(crate) fn render(&self) -> String {
        let mut out = String::with_capacity(64 * 1024);
        let title = escape(&match &self.handle {
            Some(handle) => format!("{handle} · Visual changes"),
            None => "Visual changes".to_owned(),
        });
        let _ = write!(
            out,
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title><style>{STYLE}</style></head><body><main><header><p class=\"kicker\">adlc-next visual check</p><h1>{title}</h1><p class=\"meta\">{} shots differ · {} same · rung <code>{}</code> · {} retakes · tolerance {} pixels, channel {}</p><p class=\"note\">The core compared decoded pixels. No model judged an image. A flaky shot is a warning only.</p></header>",
            self.shots.len(),
            self.same,
            escape(&self.rung),
            self.retakes,
            self.tolerance.0,
            self.tolerance.1
        );
        let dropped: Vec<&PageShot> = self.shots.iter().filter(|s| s.dropped).collect();
        if !dropped.is_empty() {
            let _ = write!(
                out,
                "<p class=\"warn\">The page holds at most {} MiB of images, so it leaves out the images of {} shots. Their links follow each shot.</p>",
                MAX_INLINE_BYTES / (1024 * 1024),
                dropped.len()
            );
        }
        out.push_str("<nav>");
        for (index, shot) in self.shots.iter().enumerate() {
            let _ = write!(
                out,
                "<a href=\"#shot-{index}\"><code>{}</code> <span class=\"badge {}\">{}</span></a>",
                escape(&shot.name),
                tone(shot.outcome),
                outcome(shot.outcome)
            );
        }
        out.push_str("</nav>");
        for (index, shot) in self.shots.iter().enumerate() {
            let _ = write!(
                out,
                "<section id=\"shot-{index}\" class=\"shot\"><h2><code>{}</code> <span class=\"badge {}\">{}</span></h2><p class=\"meta\">",
                escape(&shot.name),
                tone(shot.outcome),
                outcome(shot.outcome)
            );
            match shot.changed_pixels {
                Some(count) => {
                    let _ = write!(out, "{count} pixels differ.");
                }
                None => out.push_str("No pixel count: a side lacks the shot, or the sizes differ."),
            }
            let masks: Vec<String> = self
                .masks
                .iter()
                .filter(|(name, ..)| *name == shot.name)
                .map(|(_, x, y, w, h)| format!("{w}×{h} at {x},{y}"))
                .collect();
            if !masks.is_empty() {
                let _ = write!(out, " Masked: {}.", escape(&masks.join("; ")));
            }
            out.push_str("</p>");
            match (&shot.base, &shot.head) {
                (Some(base), Some(head)) => {
                    let (base, head) = (data_uri(base), data_uri(head));
                    let _ = write!(
                        out,
                        "<div class=\"modes\" role=\"group\"><button type=\"button\" data-mode=\"slider\" aria-pressed=\"true\">Slider</button><button type=\"button\" data-mode=\"side\">Side by side</button><button type=\"button\" data-mode=\"overlay\">Overlay</button></div><div class=\"view slider\"><div class=\"stage\"><img alt=\"Base\" src=\"{base}\"><div class=\"top\"><img alt=\"Head\" src=\"{head}\"></div></div><input type=\"range\" min=\"0\" max=\"100\" value=\"50\" aria-label=\"Head shown\"><div class=\"pair\"><figure><figcaption>Base</figcaption><img alt=\"Base\" src=\"{base}\"></figure><figure><figcaption>Head</figcaption><img alt=\"Head\" src=\"{head}\"></figure></div></div>"
                    );
                }
                (base, head) => {
                    out.push_str("<div class=\"pair\">");
                    for (label, image) in [("Base", base), ("Head", head)] {
                        match image {
                            Some(bytes) => {
                                let _ = write!(
                                    out,
                                    "<figure><figcaption>{label}</figcaption><img alt=\"{label}\" src=\"{}\"></figure>",
                                    data_uri(bytes)
                                );
                            }
                            None => {
                                let _ = write!(
                                    out,
                                    "<figure><figcaption>{label}</figcaption><p class=\"muted\">No image.</p></figure>"
                                );
                            }
                        }
                    }
                    out.push_str("</div>");
                }
            }
            if shot.dropped {
                out.push_str("<p class=\"muted\">Images left out of this page. Evidence links: ");
                let links: Vec<String> = [("base", &shot.links.0), ("head", &shot.links.1)]
                    .into_iter()
                    .filter_map(|(label, link)| {
                        link.as_ref()
                            .map(|url| format!("<a href=\"{}\">{label}</a>", escape(url)))
                    })
                    .collect();
                if links.is_empty() {
                    out.push_str("none, because origin names no repository on github.com.");
                } else {
                    out.push_str(&links.join(", "));
                }
                out.push_str("</p>");
            }
            out.push_str("</section>");
        }
        let _ = writeln!(out, "</main><script>{SCRIPT}</script></body></html>");
        out
    }
}

fn outcome(outcome: ShotOutcome) -> &'static str {
    match outcome {
        ShotOutcome::Same => "same",
        ShotOutcome::Changed => "changed",
        ShotOutcome::Added => "added",
        ShotOutcome::Removed => "removed",
        ShotOutcome::Flaky => "flaky",
    }
}

fn tone(outcome: ShotOutcome) -> &'static str {
    if outcome == ShotOutcome::Flaky {
        "warn"
    } else {
        "find"
    }
}

/// A PNG file as a `data:` URI.
fn data_uri(bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", base64(bytes))
}

/// Standard base64 with padding.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(n >> shift) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

const STYLE: &str = ":root{color-scheme:light dark;--bg:#fff;--fg:#1f2328;--muted:#59636e;--line:#d1d9e0;--card:#f6f8fa;--find:#cf222e;--warn:#9a6700;--warnbg:#fff8c5;--accent:#0969da}@media (prefers-color-scheme:dark){:root{--bg:#0d1117;--fg:#e6edf3;--muted:#9198a1;--line:#3d444d;--card:#151b23;--find:#f85149;--warn:#d29922;--warnbg:#2e2512;--accent:#4493f8}}*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,BlinkMacSystemFont,\"Segoe UI\",Helvetica,Arial,sans-serif}main{max-width:1100px;margin:0 auto;padding:24px 16px 48px}h1{font-size:1.6em;margin:.1em 0 .3em}h2{font-size:1.1em;margin:0 0 .3em}code{font:12.5px ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--card);padding:.1em .35em;border-radius:6px}a{color:var(--accent)}.kicker{margin:0;color:var(--muted);font-size:.8em;text-transform:uppercase;letter-spacing:.06em}.meta,.muted,.note{color:var(--muted)}.note{font-size:.85em}.warn{background:var(--warnbg);border:1px solid var(--warn);border-radius:8px;padding:8px 12px}nav{display:flex;flex-wrap:wrap;gap:8px;margin:16px 0}nav a{text-decoration:none;border:1px solid var(--line);border-radius:8px;padding:4px 8px;color:var(--fg)}.badge{display:inline-block;font-size:.75em;padding:.05em .55em;border:1px solid currentColor;border-radius:2em}.badge.find{color:var(--find)}.badge.warn{color:var(--warn)}.shot{border:1px solid var(--line);border-radius:12px;padding:16px;margin:16px 0;background:var(--card)}.modes{display:inline-flex;border:1px solid var(--line);border-radius:8px;overflow:hidden;margin-bottom:10px}.modes button{font:inherit;background:transparent;color:var(--fg);border:0;padding:4px 12px;cursor:pointer}.modes button[aria-pressed=true]{background:var(--accent);color:#fff}img{max-width:100%;display:block;image-rendering:pixelated}.stage{position:relative;display:inline-block;max-width:100%;border:1px solid var(--line)}.stage .top{position:absolute;inset:0;overflow:hidden;width:50%;border-right:2px solid var(--accent)}.stage .top img{max-width:none;height:100%}.view input[type=range]{display:block;width:100%;max-width:600px;margin:8px 0}.pair{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:12px}figure{margin:0}figcaption{font-size:.8em;color:var(--muted)}.view.slider .pair,.view.side .stage,.view.side input,.view.overlay .pair{display:none}.view.overlay .top{width:100%!important;border:0;opacity:.5}";

const SCRIPT: &str = "document.querySelectorAll('.shot').forEach(function(s){var v=s.querySelector('.view');if(!v)return;var top=v.querySelector('.top'),base=v.querySelector('.stage>img'),r=v.querySelector('input');function size(){var i=top.querySelector('img');i.style.width=base.clientWidth+'px'}base.addEventListener('load',size);window.addEventListener('resize',size);size();function set(){if(v.classList.contains('overlay')){top.style.opacity=r.value/100}else{top.style.width=r.value+'%';top.style.opacity=''}}r.addEventListener('input',set);s.querySelectorAll('.modes button').forEach(function(b){b.addEventListener('click',function(){s.querySelectorAll('.modes button').forEach(function(o){o.setAttribute('aria-pressed',String(o===b))});v.className='view '+b.dataset.mode;if(b.dataset.mode==='overlay'){r.style.display='block';top.style.width='100%'}else{r.style.display=''}set()})})});";

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_evidence::visual::Tolerance;

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
            ("\u{ff}", "w78="),
        ] {
            assert_eq!(base64(input.as_bytes()), expected, "{input:?}");
        }
    }

    fn shot(name: &str, outcome: ShotOutcome, base: &str, head: &str) -> Shot {
        let digest = |c: &str| vec![format!("sha256:{}", c.repeat(64))];
        Shot {
            name: name.into(),
            outcome,
            changed_pixels: Some(4),
            base: if base.is_empty() {
                vec![]
            } else {
                digest(base)
            },
            head: if head.is_empty() {
                vec![]
            } else {
                digest(head)
            },
        }
    }

    fn record(shots: Vec<Shot>) -> VisualEvidence {
        VisualEvidence {
            schema: visual::VISUAL_SCHEMA.into(),
            rung: "preview".into(),
            tree: "a".repeat(40),
            retakes: 1,
            tolerance: Tolerance::default(),
            shots,
            links: Some(visual::ImageLinks {
                web: "https://github.com/example/project".into(),
                commit: "b".repeat(40),
            }),
        }
    }

    #[test]
    fn the_page_inlines_findings_first_and_drops_images_over_the_budget() {
        // Every shot is the same: no page.
        let same = record(vec![shot("home", ShotOutcome::Same, "a", "a")]);
        assert!(VisualPage::build(&same, |_| vec![], |_| Some(vec![1])).is_none());

        let big = MAX_INLINE_BYTES / 2 - 100;
        let record = record(vec![
            shot("a-noise", ShotOutcome::Flaky, "c", "d"),
            shot("footer", ShotOutcome::Same, "e", "e"),
            shot("home", ShotOutcome::Changed, "a", "b"),
            shot("new", ShotOutcome::Added, "", "f"),
        ]);
        // `home` takes the whole budget, so the later shots drop their images.
        let page = VisualPage::build(
            &record,
            |name| {
                (name == "home")
                    .then_some(visual::Mask {
                        x: 1,
                        y: 2,
                        width: 3,
                        height: 4,
                    })
                    .into_iter()
                    .collect()
            },
            |digest| {
                Some(
                    if digest.contains(&"a".repeat(64)) || digest.contains(&"b".repeat(64)) {
                        vec![7; big]
                    } else {
                        vec![9; 10]
                    },
                )
            },
        )
        .unwrap();
        let order: Vec<(&str, bool)> = page
            .shots
            .iter()
            .map(|s| (s.name.as_str(), s.dropped))
            .collect();
        assert_eq!(order, [("home", false), ("new", false), ("a-noise", false)]);
        assert_eq!(page.same, 1);

        let mut tight = VisualPage::build(&record, |_| vec![], |_| Some(vec![7; big])).unwrap();
        tight.handle = Some("ABC-12".into());
        let dropped: Vec<&str> = tight
            .shots
            .iter()
            .filter(|s| s.dropped)
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(dropped, ["new", "a-noise"]);
        let html = tight.render();
        assert!(html.contains("<title>ABC-12 · Visual changes</title>"));
        assert!(html.contains("<h1>ABC-12 · Visual changes</h1>"));
        // A dropped shot names its evidence links instead.
        assert!(
            html.contains("https://github.com/example/project/blob/"),
            "links"
        );
        assert!(html.contains("leaves out the images of 2 shots"));
        // Nothing loads from outside: every `src` is a data URI.
        for src in html.split("src=\"").skip(1) {
            assert!(
                src.starts_with("data:image/png;base64,"),
                "{}",
                &src[..40.min(src.len())]
            );
        }
        assert!(!html.contains("<link") && !html.contains("url("));
        let masked = page.render();
        assert!(masked.contains("Masked: 3×4 at 1,2."));
    }
}
