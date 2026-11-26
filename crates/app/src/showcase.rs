//! Results agents show the user (images, videos, audio, files): a gallery
//! page on the local results server (`choices.rs`), view only. The agent gets
//! the page URL back and posts it; nothing is mailed back.
//!
//! Only files an agent listed are served, behind the server's token, and with
//! a sandbox CSP so e.g. an SVG opened full size cannot run scripts.

use std::path::PathBuf;

use serde_json::Value;
use termden_core::{HarnessId, ShowItem, Showcase};

use crate::choices::{Reply, content_type, document, esc};
use crate::state::TermdenApp;

/// Result sets kept (and persisted); older ones drop off.
const KEEP: usize = 20;
const MAX_ITEMS: usize = 50;

/// Validate a `show` request: a title and 1-50 existing files by absolute path.
pub fn parse(body: &Value) -> Result<(String, String, Vec<ShowItem>), String> {
    let text = |v: &Value, max: usize| {
        v.as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .take(max)
            .collect::<String>()
    };
    let title = text(&body["title"], 80);
    if title.is_empty() {
        return Err("missing title".into());
    }
    let raw = body["items"].as_array().cloned().unwrap_or_default();
    if !(1..=MAX_ITEMS).contains(&raw.len()) {
        return Err(format!("need 1-{MAX_ITEMS} items"));
    }
    let mut items = Vec::new();
    let mut missing = Vec::new();
    for item in &raw {
        let path = PathBuf::from(text(&item["path"], 4096));
        if !path.is_absolute() || !path.is_file() {
            missing.push(path.display().to_string());
            continue;
        }
        items.push(ShowItem {
            path,
            caption: text(&item["caption"], 160),
            description: text(&item["description"], 400),
        });
    }
    if !missing.is_empty() {
        return Err(format!(
            "not an absolute path to an existing file: {}",
            missing.join(", ")
        ));
    }
    Ok((title, text(&body["description"], 600), items))
}

impl TermdenApp {
    /// Store a result set (`r/<id>/`; `r/` always shows the newest).
    pub fn add_showcase(
        &mut self,
        from: HarnessId,
        title: String,
        description: String,
        items: Vec<ShowItem>,
    ) {
        let id = self.showcases.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let from_name = self
            .harness(from)
            .map_or("An agent".into(), |(_, h)| h.name.clone());
        let n = items.len();
        self.log_harness(
            from,
            format!("shared {n} result{}", if n == 1 { "" } else { "s" }),
        );
        if let Some(entry) = self.activity.last_mut()
            && entry.harness == Some(from)
        {
            entry.link = Some(format!("r/{id}/"));
        }
        crate::state::notify(
            &from_name,
            &format!("shared {n} result{}", if n == 1 { "" } else { "s" }),
        );
        self.showcases.push(Showcase {
            id,
            from,
            from_name,
            title,
            description,
            time: crate::state::clock(0),
            items,
        });
        let excess = self.showcases.len().saturating_sub(KEEP);
        self.showcases.drain(..excess);
        self.save();
    }

    /// GET routes under `r/`: the latest set (the stable link), the history,
    /// one older set, and files.
    pub(crate) fn showcase_route(&self, parts: &[&str]) -> Reply {
        match parts {
            ["r"] => Reply::Page(
                self.showcases
                    .last()
                    .map_or_else(|| index(self), |s| gallery(self, s, true)),
            ),
            ["r", "all"] => Reply::Page(index(self)),
            ["r", "latest"] => Reply::Page(self.showcases.last().map_or(0, |s| s.id).to_string()),
            ["r", id] => self
                .find_showcase(id)
                .map_or(Reply::NotFound, |s| Reply::Page(gallery(self, s, false))),
            ["r", id, "f", i] => self
                .find_showcase(id)
                .and_then(|s| s.items.get(i.parse::<usize>().ok()?))
                .map_or(Reply::NotFound, |item| Reply::File(item.path.clone())),
            _ => Reply::NotFound,
        }
    }

    fn find_showcase(&self, id: &str) -> Option<&Showcase> {
        let id: u64 = id.parse().ok()?;
        self.showcases.iter().find(|s| s.id == id)
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Every kept set, newest first, with the first image as a thumbnail.
fn index(app: &TermdenApp) -> String {
    let rows: String = app
        .showcases
        .iter()
        .rev()
        .map(|s| {
            let thumb = s
                .items
                .iter()
                .position(|i| content_type(&i.path).starts_with("image/"))
                .map(|i| format!("<img src=\"../{}/f/{i}\">", s.id))
                .unwrap_or_default();
            format!(
                "<a class=set href=\"../{id}/\"><div class=thumb>{thumb}</div><div><h3>{title}</h3>\
                 <p>{from} · {time} · {n} item{s}</p></div></a>",
                id = s.id,
                title = esc(&s.title),
                from = esc(&s.from_name),
                time = esc(&s.time),
                n = s.items.len(),
                s = plural(s.items.len()),
            )
        })
        .collect();
    let body = if rows.is_empty() {
        "<main class=empty><h2>Nothing shared yet</h2>\
         <p>Agents share results with termden_show_results.</p></main>"
            .to_string()
    } else {
        format!(
            "<header><div><h1>Shared results</h1><div class=meta>latest {} kept</div></div>\
             <a class=all href=\"../\">Latest</a></header>\
             <main><div class=sets>{rows}</div></main>",
            KEEP
        )
    };
    document(app, "results", SHOW_CSS, &body)
}

/// One result set as a gallery: images large (click for full size), video
/// and audio playable, other files as open/download cards.
fn gallery(app: &TermdenApp, s: &Showcase, live: bool) -> String {
    let items: String = s
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let src = if live {
                format!("{}/f/{i}", s.id)
            } else {
                format!("f/{i}")
            };
            let name = item
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let kind = content_type(&item.path);
            let media = if kind.starts_with("image/") {
                format!("<a class=media href=\"{src}\" target=_blank><img src=\"{src}\"></a>")
            } else if kind.starts_with("video/") {
                format!("<div class=media><video controls preload=metadata src=\"{src}\"></video></div>")
            } else if kind.starts_with("audio/") {
                format!("<div class=\"media audio\"><audio controls preload=metadata src=\"{src}\"></audio></div>")
            } else {
                format!(
                    "<a class=\"media file\" href=\"{src}\" target=_blank><span>{}</span></a>",
                    esc(&item
                        .path
                        .extension()
                        .map(|e| e.to_string_lossy().to_uppercase())
                        .unwrap_or_else(|| "FILE".into()))
                )
            };
            let caption = if item.caption.is_empty() { &name } else { &item.caption };
            format!(
                "<figure>{media}<figcaption><h3>{caption}</h3>{desc}<span class=path>{name}</span></figcaption></figure>",
                caption = esc(caption),
                desc = (!item.description.is_empty())
                    .then(|| format!("<p>{}</p>", esc(&item.description)))
                    .unwrap_or_default(),
                name = esc(&name),
            )
        })
        .collect();
    let body = format!(
        "<header><div><h1>{title}</h1><div class=meta>{from} · {time} · {n} item{s}</div></div>\
         <div class=nav>{newer}<a class=all href=\"{all}\">History</a></div></header>\
         <main>{desc}<div class=\"gallery{one}\">{items}</div></main>",
        title = esc(&s.title),
        from = esc(&s.from_name),
        time = esc(&s.time),
        n = s.items.len(),
        s = plural(s.items.len()),
        one = if s.items.len() == 1 { " single" } else { "" },
        desc = (!s.description.is_empty())
            .then(|| format!("<p class=question>{}</p>", esc(&s.description)))
            .unwrap_or_default(),
        all = if live { "all/" } else { "../all/" },
        newer = if live {
            ""
        } else {
            "<a class=all href=\"../\">Latest</a>"
        },
    );
    let head = if live {
        // The stable link follows the newest set: reload when it changes.
        format!(
            "{SHOW_CSS}{LIGHTBOX}<script>setInterval(async()=>{{try{{if(!document.getElementById('lb').hidden)return;if((await(await fetch('latest/')).text())!='{}')location.reload()}}catch(e){{}}}},2000)</script>",
            s.id
        )
    } else {
        format!("{SHOW_CSS}{LIGHTBOX}")
    };
    document(app, &s.title, &head, &body)
}

const SHOW_CSS: &str = "<style>
.nav{display:flex;gap:.6rem;justify-content:flex-end}
.all{color:var(--subtext);text-decoration:none;font-size:.82rem;border:1px solid color-mix(in srgb,var(--text) 12%,transparent);border-radius:8px;padding:.35rem .9rem}
.all:hover{color:var(--text);border-color:var(--accent)}
.gallery{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:1.2rem}
main:has(.single){max-width:none}
.single{grid-template-columns:1fr}
.single .media{aspect-ratio:auto;max-height:none;height:calc(100vh - 11rem)}
@media (max-width:900px){.gallery{grid-template-columns:1fr}}
figure{margin:0;background:var(--mantle);border:1.5px solid color-mix(in srgb,var(--text) 9%,transparent);border-radius:12px;overflow:hidden;display:flex;flex-direction:column}
.media{display:flex;align-items:center;justify-content:center;background:var(--crust);aspect-ratio:16/10;max-height:75vh}
.media img,.media video{width:100%;height:100%;object-fit:contain}
figure:has(a.media:hover){border-color:var(--accent)}
.media.audio{aspect-ratio:auto;padding:1.4rem}
.media.audio audio{width:100%}
.media.file{text-decoration:none;aspect-ratio:auto;padding:2.2rem}
.media.file span{font-weight:600;letter-spacing:.06em;color:var(--accent);border:1.5px solid var(--accent);border-radius:8px;padding:.6rem 1rem}
figcaption{padding:.8rem 1rem;display:flex;flex-direction:column;gap:.2rem}
figcaption p{font-size:.85rem;color:var(--subtext)}
.path{font-size:.72rem;color:var(--overlay);font-family:ui-monospace,monospace;word-break:break-all}
.sets{display:flex;flex-direction:column;gap:.7rem;max-width:860px}
.set{display:flex;gap:1rem;align-items:center;text-decoration:none;color:var(--text);background:var(--mantle);border:1.5px solid color-mix(in srgb,var(--text) 9%,transparent);border-radius:12px;padding:.6rem}
.set:hover{border-color:var(--accent)}
.set p{font-size:.8rem;color:var(--overlay)}
.thumb{width:96px;height:72px;border-radius:8px;background:var(--crust);overflow:hidden;flex-shrink:0}
.thumb img{width:100%;height:100%;object-fit:cover}
</style>";

/// Click an image to view it in place: wheel/pinch zoom, drag to pan, double
/// click to toggle, arrows (keys or buttons) to step through the set's images.
const LIGHTBOX: &str = r#"<style>
#lb{position:fixed;top:0;left:0;width:100vw;height:100svh;z-index:9;background:rgba(0,0,0,.9);display:flex;align-items:center;justify-content:center;overflow:hidden}
#lb[hidden]{display:none}
#lb img{max-width:96vw;max-height:88svh;cursor:grab;user-select:none;touch-action:none}
#lb button{position:absolute;background:color-mix(in srgb,var(--mantle) 80%,transparent);color:var(--text);border:1px solid color-mix(in srgb,var(--text) 15%,transparent);border-radius:999px;width:2.6rem;height:2.6rem;font-size:1.5rem;line-height:1;box-sizing:border-box;padding:0;display:flex;align-items:center;justify-content:center;cursor:pointer}
#lb svg{width:1.3rem;height:1.3rem;fill:none;stroke:currentColor;stroke-width:2.2;stroke-linecap:round;stroke-linejoin:round}
#lb button:hover{border-color:var(--accent);color:var(--accent)}
#lb .prev,#lb .next{top:50svh;transform:translateY(-50%)}#lb .prev{left:1rem}#lb .next{right:1rem}#lb .x{right:1rem;top:1rem}
#lb .cap{position:absolute;bottom:1rem;left:50%;transform:translateX(-50%);color:var(--text);background:color-mix(in srgb,var(--mantle) 80%,transparent);border-radius:999px;padding:.35rem 1rem;font-size:.85rem;max-width:80vw;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
</style><script>
addEventListener('DOMContentLoaded',()=>{
const imgs=[...document.querySelectorAll('figure a.media img')];
const lb=document.createElement('div');lb.id='lb';lb.hidden=true;
lb.innerHTML='<img draggable=false><button class=prev><svg viewBox="0 0 24 24"><path d="M15 5l-7 7 7 7"/></svg></button><button class=next><svg viewBox="0 0 24 24"><path d="M9 5l7 7-7 7"/></svg></button><button class=x><svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg></button><div class=cap></div>';
document.body.append(lb);
const im=lb.querySelector('img'),cap=lb.querySelector('.cap');
let i=0,z=1,x=0,y=0,drag=null;
const apply=()=>{const mx=Math.max(0,(im.offsetWidth*z-innerWidth)/2),my=Math.max(0,(im.offsetHeight*z-innerHeight)/2);x=Math.min(mx,Math.max(-mx,x));y=Math.min(my,Math.max(-my,y));im.style.transform=`translate(${x}px,${y}px) scale(${z})`};
const zoomAt=(nz,cx,cy)=>{nz=Math.min(30,Math.max(.5,nz));const px=cx-innerWidth/2,py=cy-innerHeight/2;x=px-(px-x)*nz/z;y=py-(py-y)*nz/z;z=nz;apply()};
const show=n=>{i=(n+imgs.length)%imgs.length;im.src=imgs[i].src;z=1;x=y=0;apply();
const t=imgs[i].closest('figure').querySelector('h3');cap.textContent=(t?t.textContent:'')+(imgs.length>1?'  '+(i+1)+'/'+imgs.length:'')};
const close=()=>{lb.hidden=true;im.removeAttribute('src')};
imgs.forEach((m,n)=>m.closest('a').addEventListener('click',e=>{e.preventDefault();lb.hidden=false;show(n)}));
if(imgs.length<2)lb.querySelector('.prev').remove(),lb.querySelector('.next').remove();
else{lb.querySelector('.prev').onclick=()=>show(i-1);lb.querySelector('.next').onclick=()=>show(i+1)}
lb.querySelector('.x').onclick=close;
lb.addEventListener('click',e=>{if(e.target===lb)close()});
lb.addEventListener('wheel',e=>{e.preventDefault();zoomAt(z*Math.exp(-e.deltaY*.0015),e.clientX,e.clientY)},{passive:false});
im.addEventListener('dblclick',e=>z>1.01?(z=1,x=y=0,apply()):zoomAt(2.5,e.clientX,e.clientY));
im.addEventListener('pointerdown',e=>{im.setPointerCapture(e.pointerId);drag=[e.clientX-x,e.clientY-y];im.style.cursor='grabbing'});
im.addEventListener('pointermove',e=>{if(drag){x=e.clientX-drag[0];y=e.clientY-drag[1];apply()}});
im.addEventListener('pointerup',()=>{drag=null;im.style.cursor=''});
im.addEventListener('load',apply);
addEventListener('keydown',e=>{if(lb.hidden)return;
const k=e.key;if(k=='Escape')close();
else if(k=='ArrowLeft'&&imgs.length>1)show(i-1);
else if(k=='ArrowRight'&&imgs.length>1)show(i+1);
else if(k=='+'||k=='=')zoomAt(z*1.4,innerWidth/2,innerHeight/2);
else if(k=='-')zoomAt(z/1.4,innerWidth/2,innerHeight/2);
else if(k=='0'){z=1;x=y=0;apply()}
else return;e.preventDefault()});
});
</script>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_checks_files() {
        let file = std::env::temp_dir().join("termden-showcase-test.png");
        std::fs::write(&file, b"x").unwrap();
        let ok = parse(&json!({"title": "Logos", "items": [{"path": file, "caption": "A"}]}));
        assert_eq!(ok.unwrap().2.len(), 1);
        assert!(parse(&json!({"items": [{"path": file}]})).is_err(), "title");
        assert!(parse(&json!({"title": "x", "items": []})).is_err(), "empty");
        let err = parse(&json!({"title": "x", "items": [{"path": "relative.png"}]}));
        assert!(err.unwrap_err().contains("relative.png"));
        std::fs::remove_file(file).ok();
    }
}
