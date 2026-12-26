//! The `Visual diff` pull request artifact (contract §6, "`pull-request`: artifacts").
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
pub(crate) const NAME: &str = "Visual diff";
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
    /// The Test proof summary of the run, when it has one.
    pub test_proof: Option<super::test_proof::Summary>,
    /// The published run report URL for the commit, when known.
    pub report_url: Option<String>,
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
            .and_then(|base| adlc_packs::visual_check::at_base(top, &base).ok().flatten());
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
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title><style>{STYLE}</style></head><body><main><header><p class=\"kicker\">Visual check</p><h1>{title}</h1><p class=\"intro\">{} shot{} to review · {} same</p><div class=\"summary\" aria-label=\"Shot outcomes\">",
            number(self.shots.len()),
            if self.shots.len() == 1 { "" } else { "s" },
            number(self.same)
        );
        for shot_outcome in [
            ShotOutcome::Changed,
            ShotOutcome::Added,
            ShotOutcome::Removed,
            ShotOutcome::Flaky,
        ] {
            let count = self
                .shots
                .iter()
                .filter(|s| s.outcome == shot_outcome)
                .count();
            if count > 0 {
                let _ = write!(
                    out,
                    "<span class=\"summary-item\">{} {}</span>",
                    number(count),
                    outcome(shot_outcome)
                );
            }
        }
        out.push_str("</div></header>");
        let dropped: Vec<&PageShot> = self.shots.iter().filter(|s| s.dropped).collect();
        if !dropped.is_empty() {
            let _ = write!(
                out,
                "<p class=\"warn\">The page holds at most {} MiB of images, so it leaves out the images of {} shot{}. Their links follow each shot.</p>",
                MAX_INLINE_BYTES / (1024 * 1024),
                number(dropped.len()),
                if dropped.len() == 1 { "" } else { "s" }
            );
        }
        out.push_str(
            "<details class=\"jump\"><summary>Jump to a shot</summary><nav aria-label=\"Shots\">",
        );
        for (index, shot) in self.shots.iter().enumerate() {
            let _ = write!(
                out,
                "<a href=\"#shot-{index}\"><code>{}</code> <span class=\"badge {}\">{}</span></a>",
                escape(&shot.name),
                tone(shot.outcome),
                outcome(shot.outcome)
            );
        }
        out.push_str("</nav></details>");
        for (index, shot) in self.shots.iter().enumerate() {
            let _ = write!(
                out,
                "<section id=\"shot-{index}\" class=\"shot\"><div class=\"shot-heading\"><div><p class=\"eyebrow\">Shot {}</p><h2><code>{}</code></h2></div><span class=\"badge {}\">{}</span></div>",
                number(index + 1),
                escape(&shot.name),
                tone(shot.outcome),
                outcome(shot.outcome)
            );
            let name = alt_text(&shot.name);
            match (&shot.base, &shot.head) {
                (Some(base), Some(head)) => {
                    let (base, head) = (data_uri(base), data_uri(head));
                    let _ = write!(
                        out,
                        "<div class=\"modes\" role=\"group\" aria-label=\"Comparison mode\" hidden><button type=\"button\" data-mode=\"side\" aria-pressed=\"true\">Side by side</button><button type=\"button\" data-mode=\"slider\" aria-pressed=\"false\">Slider</button><button type=\"button\" data-mode=\"overlay\" aria-pressed=\"false\">Overlay</button></div><div class=\"view side\"><p class=\"compare-key\">Base underneath · Head on top</p><div class=\"stage\" role=\"group\" aria-label=\"Base underneath; head on top\"></div><div class=\"adjust\"><label for=\"range-{index}\">Head shown</label><input id=\"range-{index}\" type=\"range\" min=\"0\" max=\"100\" value=\"50\"></div><div class=\"pair\"><figure><figcaption>Before <span>Base</span></figcaption><img alt=\"Base screenshot of {name}\" src=\"{base}\"></figure><figure><figcaption>After <span>Head</span></figcaption><img alt=\"Head screenshot of {name}\" src=\"{head}\"></figure></div></div>"
                    );
                }
                (base, head) => {
                    out.push_str("<div class=\"pair\">");
                    for (label, image) in [("Base", base), ("Head", head)] {
                        match image {
                            Some(bytes) => {
                                let _ = write!(
                                    out,
                                    "<figure><figcaption>{} <span>{label}</span></figcaption><img alt=\"{label} screenshot of {name}\" src=\"{}\"></figure>",
                                    if label == "Base" { "Before" } else { "After" },
                                    data_uri(bytes)
                                );
                            }
                            None => {
                                let _ = write!(
                                    out,
                                    "<figure><figcaption>{} <span>{label}</span></figcaption><div class=\"empty\">Image not available in this page.</div></figure>",
                                    if label == "Base" { "Before" } else { "After" }
                                );
                            }
                        }
                    }
                    out.push_str("</div>");
                }
            }
            out.push_str(
                "<div class=\"evidence\"><span class=\"evidence-label\">Evidence</span><p>",
            );
            match shot.changed_pixels {
                Some(count) => {
                    let _ = write!(out, "{} pixels differ.", number(count));
                }
                None => out.push_str("No pixel count: a side lacks the shot, or the sizes differ."),
            }
            let masks: Vec<String> = self
                .masks
                .iter()
                .filter(|(name, ..)| *name == shot.name)
                .map(|(_, x, y, w, h)| {
                    let (x, y) = (number(x), number(y));
                    let separator = if x.contains(',') || y.contains(',') {
                        ", "
                    } else {
                        ","
                    };
                    format!("{}×{} at {x}{separator}{y}", number(w), number(h))
                })
                .collect();
            if !masks.is_empty() {
                let _ = write!(out, " Masked: {}.", escape(&masks.join("; ")));
            }
            out.push_str("</p></div>");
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
        let _ = write!(
            out,
            "<section class=\"validation\" aria-labelledby=\"validation-title\"><p class=\"eyebrow\">How to read this</p><h2 id=\"validation-title\">Visual check</h2><p>The core compared decoded pixels. No model judged an image. A flaky shot is a warning only.</p><p class=\"meta\">Rung <code>{}</code> · {} retake{} · tolerance {} pixels, channel {}</p></section>",
            escape(&self.rung),
            number(self.retakes),
            if self.retakes == 1 { "" } else { "s" },
            number(self.tolerance.0),
            number(self.tolerance.1)
        );
        if let Some(summary) = &self.test_proof {
            out.push_str(&summary.visual_html(self.report_url.as_deref()));
        }
        let _ = writeln!(out, "</main><script>{SCRIPT}</script></body></html>");
        out
    }
}

/// Format recorded counts without making large numbers hard to scan.
fn number(n: impl std::fmt::Display) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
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

/// `text` for an `alt` attribute of an `<img>`, without the characters that need an entity.
/// GitHub's content filter refuses an artifact with `&` in an `<img>` tag.
fn alt_text(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '&' | '<' | '>' | '"' | '\'' | '[' | ']') && !c.is_control())
        .collect()
}

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#fff;--fg:#1f2328;--muted:#59636e;--line:#d1d9e0;--soft:#f6f8fa;--find:#a40e26;--findbg:#ffebe9;--warn:#7d4e00;--warnbg:#fff8c5;--accent:#0969da;--on-accent:#fff}
@media(prefers-color-scheme:dark){:root{--bg:#0d1117;--fg:#e6edf3;--muted:#9198a1;--line:#3d444d;--soft:#151b23;--find:#ffb3ad;--findbg:#3b1b20;--warn:#e3b341;--warnbg:#302512;--accent:#4493f8;--on-accent:#0d1117}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Helvetica,Arial,sans-serif}main{max-width:1200px;margin:auto;padding:36px 24px 72px}header{margin-bottom:18px}h1{font-size:clamp(1.7rem,3vw,2.35rem);letter-spacing:-.035em;line-height:1.2;margin:8px 0}h2{font-size:1.1rem;margin:0;overflow-wrap:anywhere}p{margin:0}code{font: .9em ui-monospace,SFMono-Regular,Menlo,monospace;overflow-wrap:anywhere}a{color:var(--accent)}:focus-visible{outline:2px solid var(--accent);outline-offset:3px}.kicker,.eyebrow,.evidence-label{color:var(--muted);font-size:.73rem;font-weight:600;letter-spacing:.07em;text-transform:uppercase}.intro,.meta,.muted{color:var(--muted)}.intro{font-size:.9rem}.summary{display:flex;flex-wrap:wrap;gap:6px;margin-top:15px}.summary-item{border:1px solid var(--line);border-radius:20px;color:var(--muted);font-size:.78rem;padding:3px 10px;font-variant-numeric:tabular-nums}.warn:not(.badge){background:var(--warnbg);border:1px solid var(--warn);border-radius:8px;padding:10px 12px;font-size:.85rem}.jump{margin:16px 0 20px;font-size:.85rem;color:var(--muted)}summary{cursor:pointer}nav{display:flex;flex-wrap:wrap;gap:8px;margin:12px 0}nav a{text-decoration:none;border:1px solid var(--line);border-radius:8px;padding:5px 9px;color:var(--fg)}.badge{display:inline-block;font-size:.72rem;font-weight:600;padding:3px 10px;border-radius:20px;white-space:nowrap}.badge.find{color:var(--find);background:var(--findbg)}.badge.warn{color:var(--warn);background:var(--warnbg)}.shot{border:1px solid var(--line);border-radius:12px;padding:20px;margin:0 0 20px;scroll-margin-top:16px}.shot-heading{display:flex;align-items:center;justify-content:space-between;gap:16px;margin-bottom:16px}.eyebrow{margin-bottom:4px}.modes{display:inline-flex;flex-wrap:wrap;gap:3px;background:var(--soft);border:1px solid var(--line);border-radius:8px;padding:3px;margin-bottom:16px}.modes[hidden]{display:none}.modes button{font:inherit;font-size:.82rem;background:transparent;color:var(--fg);border:0;border-radius:5px;padding:6px 11px;cursor:pointer}.modes button[aria-pressed=true]{background:var(--accent);color:var(--on-accent)}.pair{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:14px}figure{min-width:0;margin:0}figcaption{font-weight:600;font-size:.83rem;margin-bottom:8px}figcaption span{font-weight:400;color:var(--muted);margin-left:4px}figure img{display:block;max-width:100%;height:auto;border:1px solid var(--line);border-radius:6px}.empty{display:grid;place-items:center;min-height:150px;background:var(--soft);border:1px dashed var(--line);border-radius:6px;color:var(--muted);font-size:.85rem;text-align:center;padding:16px}.compare-key{margin:0 0 8px;color:var(--muted);font-size:.82rem}.stage{position:relative;max-width:100%;overflow:hidden;background:var(--soft);outline:1px solid var(--line)}.stage>img,.stage .top{position:absolute;top:0;left:0}.stage img{display:block;height:auto}.stage .top{height:100%;overflow:hidden;border-right:2px solid var(--accent)}.stage .top img{max-width:none}.adjust{display:flex;align-items:center;gap:12px;margin-top:14px;color:var(--muted);font-size:.82rem}.adjust input{width:min(100%,400px);accent-color:var(--accent)}.view.slider .pair,.view.overlay .pair,.view.side .compare-key,.view.side .stage,.view.side .adjust{display:none}.view.overlay .top{border:0}.evidence{display:flex;align-items:baseline;flex-wrap:wrap;gap:4px 14px;margin-top:16px;padding-top:14px;border-top:1px solid var(--line);font-size:.85rem;color:var(--muted);font-variant-numeric:tabular-nums}.shot>.muted{margin-top:12px;font-size:.85rem;overflow-wrap:anywhere}.validation{background:var(--soft);border:1px solid var(--line);border-radius:12px;padding:20px;margin-top:32px}.validation p:not(.eyebrow){margin-top:8px;font-size:.85rem}.validation .meta{font-variant-numeric:tabular-nums}@media(max-width:600px){main{padding:24px 16px 48px}.shot{padding:14px}.pair{grid-template-columns:minmax(0,1fr)}.adjust{align-items:flex-start;flex-direction:column;gap:4px}.adjust input{width:100%}}@media(prefers-reduced-motion:reduce){*,*::before,*::after{scroll-behavior:auto!important;animation:none!important;transition:none!important}}
"#;

const SCRIPT: &str = r#"
document.querySelectorAll('.shot').forEach(function(shot){
  var view=shot.querySelector('.view'), modes=shot.querySelector('.modes');
  if(!view || !modes)return;
  var images=view.querySelectorAll('.pair img'), stage=view.querySelector('.stage'), range=view.querySelector('input'), label=view.querySelector('label');
  function ready(){
    if(stage.children.length || !images[0].naturalWidth || !images[1].naturalWidth)return;
    var width=Math.max(images[0].naturalWidth,images[1].naturalWidth), height=Math.max(images[0].naturalHeight,images[1].naturalHeight);
    var base=images[0].cloneNode(), head=images[1].cloneNode(), top=document.createElement('div');
    top.className='top'; top.appendChild(head); stage.appendChild(base); stage.appendChild(top);
    stage.style.width=width+'px'; stage.style.aspectRatio=width+' / '+height;
    base.style.width=(images[0].naturalWidth/width*100)+'%';
    function size(){head.style.width=(stage.clientWidth*images[1].naturalWidth/width)+'px'}
    function set(){
      var overlay=view.classList.contains('overlay');
      top.style.width=overlay?'100%':range.value+'%'; top.style.opacity=overlay?range.value/100:'';
      label.textContent=overlay?'Head opacity':'Head shown';
    }
    range.addEventListener('input',set); window.addEventListener('resize',size);
    modes.querySelectorAll('button').forEach(function(button){button.addEventListener('click',function(){
      modes.querySelectorAll('button').forEach(function(other){other.setAttribute('aria-pressed',String(other===button))});
      view.className='view '+button.dataset.mode; size(); set();
    })});
    set(); modes.hidden=false;
  }
  images.forEach(function(image){image.addEventListener('load',ready)}); ready();
});
"#;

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
        assert!(masked.contains("1 changed") && masked.contains("1 added"));
        assert!(masked.contains("1 flaky") && masked.contains("A flaky shot is a warning only."));
        assert!(
            masked.find("Before <span>Base</span>").unwrap()
                < masked.find("Evidence</span>").unwrap()
        );
        assert!(masked.contains("class=\"view side\""));
        assert!(masked.contains("aria-label=\"Comparison mode\" hidden"));
        assert!(masked.contains("data-mode=\"side\" aria-pressed=\"true\""));
        assert!(masked.contains("Image not available in this page."));
        // Each recorded image appears once, even when comparison controls are available.
        assert_eq!(masked.matches("src=\"data:image/png;base64,").count(), 5);
        assert!(masked.contains("prefers-color-scheme:dark"));
        assert!(masked.contains("prefers-reduced-motion:reduce"));

        let mut readable = page.clone();
        readable.shots[0].changed_pixels = Some(1_234_567);
        readable.tolerance = (10_000, 12);
        let html = readable.render();
        assert!(html.contains("1,234,567 pixels differ."));
        assert!(html.contains("tolerance 10,000 pixels, channel 12"));
        readable.shots.truncate(1);
        readable.shots[0].outcome = ShotOutcome::Removed;
        readable.shots[0].changed_pixels = None;
        readable.shots[0].head = None;
        readable.shots[0].name = "<untrusted>".into();
        readable
            .masks
            .push(("<untrusted>".into(), 1_234, 5_678, 12_000, 34_000));
        let missing = readable.render();
        // GitHub's content filter takes both pages as published.
        for page in [&html, &missing] {
            let published = super::super::artifacts::space_after_links(page);
            assert_eq!(
                super::super::artifacts::host_filter_problem(&published),
                None
            );
        }
        assert!(missing.contains("1 shot to review"));
        assert!(missing.contains("1 removed"));
        assert!(missing.contains("&lt;untrusted&gt;"));
        // An image's alt text drops the characters that need an entity.
        assert!(missing.contains("alt=\"Base screenshot of untrusted\""));
        assert!(!missing.contains("<untrusted>"));
        assert!(missing.contains("No pixel count: a side lacks the shot, or the sizes differ."));
        assert!(missing.contains("Masked: 12,000×34,000 at 1,234, 5,678."));
        assert!(missing.contains("Image not available in this page."));
        assert!(!missing.contains("aria-label=\"Comparison mode\" hidden"));
        for (value, expected) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (1_000_000, "1,000,000"),
        ] {
            assert_eq!(number(value), expected);
        }
    }
}
