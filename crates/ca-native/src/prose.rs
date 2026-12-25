//! An answer's Markdown drawn as VS Code's chat draws it: 13 px text at a line and a half, headings in their sizes,
//! inline code in the editor's font on `textPreformat.background`, fenced code in a bordered box with the theme's
//! token colours, lists with their bullets and numbers, links in `textLink.foreground`. An answer is written a piece
//! at a time: each block is a view of its own that stays while the answer grows, and only the block that changed
//! (the last) is laid out again. In the chat's thread an answer builds views for its last blocks only, by what their
//! views weigh ([`Cap`]): the blocks before them are one row that builds more of them.

use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;

use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::kurbo::Rect;
use floem::reactive::{
    Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_memo, create_rw_signal,
};
use floem::style::{CursorStyle, FlexDirection, Position, TextOverflow};
use floem::text::{Attrs, AttrsList, FamilyOwned, LineHeightValue, Style as Slant, TextLayout, Weight};
use floem::views::{
    Decorators, container, dyn_container, dyn_stack, empty, h_stack, label, rich_text, scroll, stack, text_input,
    v_stack,
};
use floem::{AnyView, IntoView, View, ViewId};
use floem_renderer::Renderer as _;

use crate::citations::{self, Target};
use crate::highlight::{Line, Snippet};
use crate::markdown::{Block, Callout, Definitions, Text};
use crate::state::Ui;
use crate::widgets::tip::tooltip;
use crate::widgets::{MONO_FONT, UI_FONT};

static UI: LazyLock<Vec<FamilyOwned>> = LazyLock::new(|| FamilyOwned::parse_list(&UI_FONT).collect());
static MONO: LazyLock<Vec<FamilyOwned>> = LazyLock::new(|| FamilyOwned::parse_list(&MONO_FONT).collect());

/// An answer's text, drawn from its Markdown as it is written.
pub fn answer(ui: Ui, text: RwSignal<String>) -> impl IntoView {
    answer_quoting(ui, text, None, None)
}

/// A selection made in an answer's words, as it is offered to be quoted: the text selected, the view of the block
/// it is in, and where it is in that view.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub text: String,
    pub view: floem::ViewId,
    pub rect: Rect,
}

/// What an answer's words tell of a selection made in them: `picked` is told each one made, and none when it is
/// gone; `held` says whether a press is on what was offered for it (its toolbar), so the selection stays though the
/// words lose the keys.
#[derive(Clone)]
pub struct Quoting {
    pub picked: Rc<dyn Fn(Option<Picked>)>,
    pub held: Rc<dyn Fn() -> bool>,
}

/// An answer's text whose selections are told to `quoting` (an answer of the chat, to reply quoting a part of it),
/// its views built for the blocks `cap` lets be (none: all of them).
pub fn answer_quoting(ui: Ui, text: RwSignal<String>, quoting: Option<Quoting>, cap: Option<Cap>) -> impl IntoView {
    let blocks = blocks_of(text);
    match cap {
        Some(cap) => capped(ui, blocks, quoting, cap),
        None => blocks_view(ui, blocks, quoting, None).into_any(),
    }
}

/// How many of an answer's blocks have views, in a list that reads only some of them (the chat's thread): while the
/// list is read at its end, the last blocks that weigh `most` together ([`crate::markdown::weight`]); read back,
/// nothing above goes and those that come are built until they weigh half as much again, then kept, not built,
/// until it is read at its end again. The blocks before those built are one row, 'N earlier blocks · Show'.
#[derive(Clone)]
pub struct Cap {
    pub most: usize,
    /// Whether the list is read at its end (tracked).
    pub follows: Rc<dyn Fn() -> bool>,
    /// The person asked to read earlier blocks: the list is read back from now.
    pub read_back: Rc<dyn Fn()>,
}

/// The blocks an answer builds: from `from` up to `until` (none: to the end); and, to tell what changed next time,
/// how many blocks it had and whether the list was read at its end then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub from: usize,
    pub until: Option<usize>,
    len: usize,
    followed: bool,
}

/// The first of the last blocks before `end` that weigh at most `most` together (one at least), each weighing
/// `weight(n)`.
pub fn last_within(end: usize, most: usize, weight: impl Fn(usize) -> usize) -> usize {
    let (mut first, mut sum) = (end, 0);
    while first > 0 {
        let w = weight(first - 1);
        if first < end && sum + w > most {
            break;
        }
        (first, sum) = (first - 1, sum + w);
    }
    first
}

impl Window {
    /// The window of an answer of `len` blocks just built: its last blocks within the most.
    pub fn new(len: usize, follows: bool, most: usize, weight: impl Fn(usize) -> usize) -> Window {
        Window { from: last_within(len, most, weight), until: None, len, followed: follows }
    }

    /// Where it goes once the answer has `len` blocks and the list is read at its end or not (`follows`). Read at its
    /// end, blocks go from the top only once those built weigh a quarter more than the most (some at a time, not
    /// one at each block), and only as blocks come; come back to the end (it was read back), it is the last blocks
    /// within the most at once. Read back, nothing built goes (what is read stays); those that come are built until
    /// they weigh half as much again as the most, and the rest kept. Fewer blocks than before (the text said again):
    /// its last blocks.
    pub fn next(self, len: usize, follows: bool, most: usize, weight: impl Fn(usize) -> usize) -> Window {
        let weighs = |from: usize| (from..len).map(&weight).sum::<usize>();
        if len < self.len {
            return Window::new(len, follows, most, weight);
        }
        let grew = len > self.len;
        let (mut from, mut until) = (self.from.min(len), self.until);
        if follows {
            until = None;
            if !self.followed {
                from = last_within(len, most, &weight);
            } else if grew && weighs(from) > most + most / 4 {
                from = from.max(last_within(len, most, &weight));
            }
        } else if until.is_none() && grew && weighs(from) > most + most / 2 {
            until = Some(len);
        }
        Window { from, until, len, followed: follows }
    }

    /// 'Show' pressed: the blocks before those built that weigh the most are built too.
    pub fn earlier(self, most: usize, weight: impl Fn(usize) -> usize) -> Window {
        Window { from: last_within(self.from, most, weight), ..self }
    }

    /// The blocks built, of `len`.
    pub fn range(self, len: usize) -> Range<usize> {
        let end = self.until.map_or(len, |u| u.min(len));
        self.from.min(end)..end
    }
}

/// An answer's blocks, those the window has views for: the blocks before them one row that builds more of them.
fn capped(ui: Ui, blocks: Memo<Vec<Rc<Block>>>, q: Option<Quoting>, cap: Cap) -> AnyView {
    let most = cap.most;
    let weigh = move |n: usize| blocks.with_untracked(|b| b.get(n).map_or(0, |b| crate::markdown::weight(b)));
    // The block words are picked in, as last told: the pick is closed once that block's view goes.
    let at = Rc::new(std::cell::Cell::new(None::<usize>));
    let window = windowed(blocks, &cap, q.as_ref().map(|q| (q.picked.clone(), at.clone())));
    let built = create_memo(move |_| window.with(|w| (w.from, w.until)));
    let defs = create_memo(move |_| blocks.with(|b| crate::markdown::definitions(b)));
    let list = dyn_stack(
        move || {
            let (from, until) = built.get();
            blocks.with(|b| in_window(b, from, until))
        },
        |(n, b): &(usize, Rc<Block>)| (*n, shape(b)),
        move |(n, b): (usize, Rc<Block>)| {
            block(ui, n, &b, blocks, q.clone().map(|q| in_block(q, n, at.clone())), None, defs)
        },
    )
    .style(|s| s.flex_col().width_full().min_width(0.0));
    let read_back = cap.read_back.clone();
    let more = move || {
        read_back();
        window.update(|w| *w = w.earlier(most, weigh));
    };
    v_stack((earlier_blocks(ui, move || built.get().0, more), list))
        .style(move |s| s.width_full().min_width(0.0).apply_if(blocks.with(|b| b.is_empty()), |s| s.hide()))
        .into_any()
}

/// The blocks built from `from` up to `until` (none: the end), each by its place in the answer.
fn in_window(b: &[Rc<Block>], from: usize, until: Option<usize>) -> Vec<(usize, Rc<Block>)> {
    let r = Window { from, until, ..Window::default() }.range(b.len());
    b[r.clone()].iter().cloned().zip(r).map(|(b, n)| (n, b)).collect()
}

/// A block's quoting: a pick made in it is told as before, and the block it is in kept (`at`); none told by it clears
/// that only if the pick was its own.
fn in_block(q: Quoting, n: usize, at: Rc<std::cell::Cell<Option<usize>>>) -> Quoting {
    let tell = q.picked.clone();
    let picked = Rc::new(move |p: Option<Picked>| {
        if p.is_some() {
            at.set(Some(n));
        } else if at.get() == Some(n) {
            at.set(None);
        }
        tell(p);
    });
    Quoting { picked, ..q }
}

/// Where words picked in an answer are told, and the block they are in (none: nothing is picked).
type Pick = (Rc<dyn Fn(Option<Picked>)>, Rc<std::cell::Cell<Option<usize>>>);

/// The window of an answer's blocks, moved as they stream in and as the list is read at its end or back. Words picked
/// in it (`picked`) are picked no more once their block is no longer built (blocks before it let go, the text said
/// again shorter), never while it still is.
fn windowed(blocks: Memo<Vec<Rc<Block>>>, cap: &Cap, picked: Option<Pick>) -> RwSignal<Window> {
    let most = cap.most;
    let weigh = move |n: usize| blocks.with_untracked(|b| b.get(n).map_or(0, |b| crate::markdown::weight(b)));
    let first = blocks.with_untracked(Vec::len);
    let window = create_rw_signal(Window::new(first, floem::reactive::untrack(|| (cap.follows)()), most, weigh));
    let follows = cap.follows.clone();
    create_effect(move |_| {
        let follows = follows();
        let len = blocks.with(Vec::len);
        let old = window.get_untracked();
        let new = old.next(len, follows, most, weigh);
        if new != old {
            window.set(new);
        }
        // Words picked in a block let go are picked no more.
        if let Some((tell, at)) = &picked
            && let Some(n) = at.get()
            && !new.range(len).contains(&n)
        {
            at.set(None);
            tell(None);
        }
    });
    window
}

/// 'N earlier blocks · Show': a quiet row over the blocks built, while some before them are not.
fn earlier_blocks(ui: Ui, kept: impl Fn() -> usize + Copy + 'static, more: impl Fn() + 'static) -> impl IntoView {
    let t = ui.colors;
    let words = move || match kept() {
        1 => "1 earlier block · Show".to_string(),
        n => format!("{n} earlier blocks · Show"),
    };
    crate::widgets::pressable(label(words), more).style(move |s| {
        crate::widgets::look::quiet_row(s, &t.get()).margin_bottom(8.0).apply_if(kept() == 0, |s| s.hide())
    })
}

/// An answer's blocks as its words stream in: each time they grow only the blocks after the settled ones are read
/// again (`markdown::Stream`), and the settled ones stay the same blocks, so the views of the blocks before the one
/// being written are not laid out again.
fn blocks_of(text: RwSignal<String>) -> Memo<Vec<Rc<Block>>> {
    let stream = RefCell::new(crate::markdown::Stream::default());
    create_memo(move |_| text.with(|t| stream.borrow_mut().read(t)))
}

/// Where a link's address leads, as a document reads it.
pub type Targeting = Box<dyn Fn(&str) -> Option<Target>>;

/// A picture drawn, by its address and its words.
pub type Picturing = Box<dyn Fn(&str, &str) -> AnyView>;

/// What a document drawn by the answers' renderer (a Markdown file's preview) does that an answer does not: where
/// its links lead and what a click on one does, how its pictures are drawn, and the view each of its blocks is.
pub struct Doc {
    /// Where a link's address leads (a path is the document's own, read from its folder); none: nowhere.
    pub target: Targeting,
    /// What a click on a link does.
    pub follow: Box<dyn Fn(&Target)>,
    /// A picture of it drawn, by its address and its words.
    pub picture: Picturing,
    /// Told each block's view as it is made, by the block's place in the document.
    pub placed: Box<dyn Fn(usize, floem::ViewId)>,
}

/// A document's blocks drawn as an answer's are: read off the window's thread by whoever has it, each block laid
/// out again only when it changes.
pub fn document(ui: Ui, blocks: Memo<Vec<Rc<Block>>>, doc: Doc) -> impl View {
    blocks_view(ui, blocks, None, Some(Rc::new(doc)))
}

fn blocks_view(ui: Ui, blocks: Memo<Vec<Rc<Block>>>, quoting: Option<Quoting>, doc: Option<Rc<Doc>>) -> impl View {
    let defs = create_memo(move |_| blocks.with(|b| crate::markdown::definitions(b)));
    dyn_stack(
        move || blocks.get().into_iter().enumerate().collect::<Vec<_>>(),
        |(n, b): &(usize, Rc<Block>)| (*n, shape(b)),
        move |(n, b): (usize, Rc<Block>)| {
            let view = block(ui, n, &b, blocks, quoting.clone(), doc.clone(), defs);
            if let Some(d) = &doc {
                (d.placed)(n, view.id());
            }
            view
        },
    )
    .style(move |s| s.flex_col().width_full().min_width(0.0).apply_if(blocks.with(|b| b.is_empty()), |s| s.hide()))
}

/// A paragraph that is only pictures (and the spaces between them): their addresses and words.
fn pictures_only(t: &Text) -> Option<Vec<(String, String)>> {
    if t.pictures.is_empty() {
        return None;
    }
    let mut rest = t.text.clone().into_bytes();
    for (r, _) in &t.pictures {
        rest[r.clone()].fill(b' ');
    }
    rest.iter()
        .all(u8::is_ascii_whitespace)
        .then(|| t.pictures.iter().map(|(r, src)| (src.clone(), t.text[r.clone()].to_string())).collect())
}

/// What a block's view is made for: its kind, and what of it the view is built with. Its text is not of it, so a
/// block that grows keeps its view.
fn shape(b: &Block) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::mem::discriminant(b).hash(&mut h);
    match b {
        Block::Heading(level, _) => level.hash(&mut h),
        Block::Item { depth, marker, task, .. } => (depth, marker, task).hash(&mut h),
        Block::Within { quote, callout, list, block } => (quote, callout, list, shape(block)).hash(&mut h),
        Block::Callout(kind, _) => kind.hash(&mut h),
        Block::Code { lang, name, .. } => (lang, name).hash(&mut h),
        Block::Table { align, .. } => align.hash(&mut h),
        // A paragraph of pictures is drawn as them (in a document), so its pictures are what it is made for.
        Block::Paragraph(t) => t.pictures.iter().for_each(|(_, src)| src.hash(&mut h)),
        _ => {}
    }
    h.finish()
}

fn block(
    ui: Ui,
    n: usize,
    first: &Block,
    blocks: Memo<Vec<Rc<Block>>>,
    q: Option<Quoting>,
    doc: Option<Rc<Doc>>,
    defs: Memo<Definitions>,
) -> AnyView {
    // The block as it is now: only a change to it lays it out again.
    let now = create_memo(move |_| blocks.with(|b| b.get(n).cloned()));
    block_of(ui, n, first, now, blocks, q, doc, defs, n != 0)
}

/// The colour a callout is drawn in, and its icon.
fn callout_look(kind: Callout, c: &crate::colors::Colors) -> (floem::peniko::Color, &'static str) {
    match kind {
        Callout::Note => (c.link, "info"),
        Callout::Tip => (c.ok, "lightbulb"),
        Callout::Important => (
            if c.dark {
                floem::peniko::Color::rgb8(0xab, 0x7d, 0xf8)
            } else {
                floem::peniko::Color::rgb8(0x82, 0x50, 0xdf)
            },
            "report",
        ),
        Callout::Warning => (c.warning, "warning"),
        Callout::Caution => (c.error, "error"),
    }
}

/// A block's view, `now` as it is now; `spaced`: with space over it (none over an answer's first, nor over the
/// first block in a quote, whose quote has it).
#[allow(clippy::too_many_arguments)]
fn block_of(
    ui: Ui,
    n: usize,
    first: &Block,
    now: Memo<Option<Rc<Block>>>,
    blocks: Memo<Vec<Rc<Block>>>,
    q: Option<Quoting>,
    doc: Option<Rc<Doc>>,
    defs: Memo<Definitions>,
    spaced: bool,
) -> AnyView {
    let t = ui.colors;
    let words = move || {
        let words = now.with(|b| match b.as_deref() {
            Some(
                Block::Paragraph(t)
                | Block::Heading(_, t)
                | Block::Item { text: t, .. }
                | Block::Callout(_, t)
                | Block::Note { text: t, .. },
            ) => t.clone(),
            _ => Text::default(),
        });
        // Its references are links once their labels are defined, wherever in the text that is.
        if words.cited.is_empty() { words } else { defs.with(|d| crate::markdown::resolve(&words, d)) }
    };
    let over = move |px: f64| if spaced { px } else { 0.0 };
    match first {
        Block::Paragraph(t) if doc.is_some() && pictures_only(t).is_some() => {
            let d = doc.as_deref().expect("a document");
            let shown = pictures_only(t).unwrap_or_default();
            floem::views::h_stack_from_iter(shown.iter().map(|(src, alt)| (d.picture)(src, alt)))
                .style(move |s| s.flex_wrap(floem::style::FlexWrap::Wrap).gap(4.0).width_full().margin_top(over(8.0)))
                .into_any()
        }
        Block::Paragraph(_) => prose(ui, words, 13.0, false, q, doc).style(move |s| s.margin_top(over(8.0))).into_any(),
        Block::Heading(level, _) => {
            let size = match level {
                1 => 20.0,
                2 => 16.0,
                3 => 14.0,
                _ => 13.0,
            };
            prose(ui, words, size, true, q, doc).style(move |s| s.margin_top(over(16.0))).into_any()
        }
        Block::Item { depth, marker, task, .. } => {
            let (depth, marker, task) = (*depth as f64, marker.clone(), *task);
            // A task's box, ticked or not, in its bullet's place (after its number).
            let numbered = marker.starts_with(|c: char| c.is_ascii_digit());
            let marker = if task.is_some() && !numbered { String::new() } else { marker };
            // Made only for a task's item (a change of `task` makes the block anew): a list of plain items makes no
            // box and no icon's text to shape.
            let task_box = match task {
                Some(ticked) => container(
                    crate::icons::icon("check", 12.0)
                        .style(move |s| s.color(t.get().fg).apply_if(!ticked, |s| s.hide())),
                )
                .style(move |s| {
                    s.width(14.0)
                        .height(14.0)
                        .margin_top(3.0)
                        .margin_right(6.0)
                        .items_center()
                        .justify_center()
                        .border(1.0)
                        .border_radius(3.0)
                        .border_color(t.get().desc)
                        .flex_shrink(0.0_f32)
                })
                .into_any(),
                None => empty().into_any(),
            };
            // The list's bullets stand on the side of its first item's direction (told when it changes, as its
            // first strong letter may come later in the stream); each item's words take their own.
            let rtl = create_memo(move |_| blocks.with(|b| crate::bidi::list_rtl(b, n)));
            // A left-to-right item of a right-to-left list stands beside its marker (as a browser's), not across
            // the row from it: its natural width, up to the row's.
            let beside = create_memo(move |_| rtl.get() && !crate::bidi::any_rtl_line(&words().text));
            h_stack((
                label(move || marker.clone()).style(move |s| {
                    let s = s.min_width(22.0).line_height(1.5).color(t.get().fg).selectable(false);
                    if rtl.get() { s.padding_left(6.0).justify_start() } else { s.padding_right(6.0).justify_end() }
                }),
                task_box,
                prose(ui, words, 13.0, false, q, doc).style(move |s| {
                    if beside.get() {
                        s.width(floem::unit::PxPctAuto::Auto)
                            .max_width_full()
                            .flex_grow(0.0_f32)
                            .flex_shrink(1.0_f32)
                            .min_width(0.0)
                    } else {
                        s.flex_grow(1.0_f32).flex_basis(0.0)
                    }
                }),
            ))
            .style(move |s| {
                let s = s.width_full().min_width(0.0).margin_top(over(4.0));
                if rtl.get() {
                    s.flex_direction(FlexDirection::RowReverse).padding_right(depth * 20.0)
                } else {
                    s.padding_left(depth * 20.0)
                }
            })
            .into_any()
        }
        Block::Within { quote, callout, list, block: inner } => {
            let (quote, callout, list) = (*quote, *callout, *list);
            let inner_now = create_memo(move |_| {
                now.with(|b| match b.as_deref() {
                    Some(Block::Within { block, .. }) => Some(Rc::new((**block).clone())),
                    _ => None,
                })
            });
            // The first block of a quote has the space over the quote; the others theirs, inside its bars.
            let before = blocks.with_untracked(|b| match n.checked_sub(1).and_then(|p| b.get(p)).map(|b| &**b) {
                Some(Block::Within { quote, .. }) => *quote,
                _ => 0,
            });
            let opens = quote > before;
            let view = block_of(ui, n, inner, inner_now, blocks, q, doc, defs, spaced && !opens);
            let rtl = create_memo(move |_| {
                inner_now.with(|b| matches!(b.as_deref(), Some(Block::Paragraph(t)) if crate::bidi::rtl(&t.text)))
            });
            let mut view = container(view)
                .style(move |s| {
                    let s = s.width_full().min_width(0.0);
                    if list == 0 { s } else { s.padding_left(f64::from(list - 1) * 20.0 + 22.0) }
                })
                .into_any();
            for deep in (0..quote).rev() {
                let outer = deep == 0;
                // The space over a quote opened here is inside the bars of those it is in.
                let first = opens && deep == before;
                view = container(view)
                    .style(move |s| {
                        let c = t.get();
                        let bar = match callout {
                            Some(k) if outer => callout_look(k, &c).0,
                            _ => c.quote_border,
                        };
                        let s = s
                            .width_full()
                            .min_width(0.0)
                            .border_color(bar)
                            .apply_if(first, |s| s.margin_top(over(8.0)));
                        if rtl.get() {
                            s.padding_right(10.0).border_right(4.0)
                        } else {
                            s.padding_left(10.0).border_left(4.0)
                        }
                    })
                    .into_any();
            }
            view
        }
        Block::Callout(kind, _) => {
            let kind = *kind;
            let title = move || {
                let w = words();
                if w.text.trim().is_empty() { Text { text: kind.name().to_string(), ..Text::default() } } else { w }
            };
            h_stack((
                crate::icons::icon(callout_look(kind, &t.get_untracked()).1, 14.0)
                    .style(move |s| s.margin_top(3.0).color(callout_look(kind, &t.get()).0)),
                prose(ui, title, 13.0, true, q, doc)
                    .style(move |s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)),
            ))
            .style(move |s| {
                s.width_full().min_width(0.0).gap(6.0).margin_top(over(8.0)).color(callout_look(kind, &t.get()).0)
            })
            .into_any()
        }
        Block::Definition { .. } => empty().style(|s| s.hide()).into_any(),
        Block::Note { label: name, .. } => {
            let name = name.clone();
            let number = move || {
                defs.with(|d| d.notes.get(&name).map(|n| format!("{n}.")).unwrap_or_else(|| name[1..].to_string()))
            };
            h_stack((
                label(number).style(move |s| {
                    s.min_width(22.0)
                        .padding_right(6.0)
                        .justify_end()
                        .line_height(1.5)
                        .font_size(12.0)
                        .color(t.get().desc)
                        .selectable(false)
                }),
                prose(ui, words, 12.0, false, q, doc).style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)),
            ))
            .style(move |s| s.width_full().min_width(0.0).margin_top(over(4.0)))
            .into_any()
        }
        Block::Code { lang, name, .. } => {
            let text = move || {
                now.with(|b| match b.as_deref() {
                    Some(Block::Code { text, .. }) => text.clone(),
                    _ => String::new(),
                })
            };
            if crate::diagrams::kind_of(lang).is_some() {
                let closed =
                    create_memo(move |_| now.with(|b| matches!(b.as_deref(), Some(Block::Code { closed: true, .. }))));
                return crate::diagrams::block(ui, lang, name, text, closed)
                    .style(move |s| s.margin_top(over(8.0)))
                    .into_any();
            }
            // A shell block may be run by the person (Run on its bar), once its fence is closed.
            let closed =
                create_memo(move |_| now.with(|b| matches!(b.as_deref(), Some(Block::Code { closed: true, .. }))));
            let lang_of = lang.clone();
            let runs = create_memo(move |_| closed.get() && runnable(&lang_of, &text()));
            code_with(ui, lang, name, text, None, Some(runs)).style(move |s| s.margin_top(over(8.0))).into_any()
        }
        Block::Table { .. } => table(ui, now, q, doc, defs).style(move |s| s.margin_top(over(8.0))).into_any(),
        Block::Rule => empty()
            .style(move |s| {
                s.height(1.0).width_full().margin_top(over(12.0)).margin_bottom(4.0).background(t.get().widget_border)
            })
            .into_any(),
    }
}

/// What a block's text is laid out as: wrapped to its width, the runs of inline code (drawn on their background),
/// the places its links lead to, and the text itself (what a selection of it copies).
#[derive(Clone, Default)]
struct Laid {
    layout: TextLayout,
    marks: Vec<Range<usize>>,
    links: Vec<(Range<usize>, Target)>,
    text: String,
    /// Whether a line of it goes right to left: it is then laid out to its whole width, so the shaper stands that
    /// line on the right.
    rtl: bool,
    /// Its struck runs.
    struck: Vec<Range<usize>>,
}

/// Where a text's links lead: its own links (to the web or the project's files), and the citations of the
/// project's files in its inline code and in its plain words. In the order they come in the text.
fn cited(words: &Text, files: &HashSet<String>) -> Vec<(Range<usize>, Target)> {
    let mut out: Vec<(Range<usize>, Target)> =
        words.links.iter().filter_map(|(r, href)| Some((r.clone(), citations::target(href, files)?))).collect();
    for (r, style) in &words.spans {
        if style.code
            && !style.link
            && let Some(mut at) = citations::parse_ref(&words.text[r.clone()])
            && let Some(path) = citations::known(files, &at.path)
        {
            at.path = path;
            out.push((r.clone(), Target::File(at)));
        }
    }
    let marked = |r: &Range<usize>| words.spans.iter().any(|(s, _)| s.start < r.end && r.start < s.end);
    for (r, at) in citations::find_refs(&words.text, files) {
        if !marked(&r) {
            out.push((r, Target::File(at)));
        }
    }
    out.sort_by_key(|(r, _)| r.start);
    out
}

/// The place in the text under a point of it (a byte offset), and whether the point is on the text.
fn offset(layout: &TextLayout, x: f64, y: f64) -> (usize, bool) {
    let hit = layout.hit_point(floem::kurbo::Point::new(x.max(0.0), y.max(0.0)));
    let start = layout.lines_range().get(hit.line).map(|r| r.start).unwrap_or(0);
    (start + hit.index, hit.is_inside)
}

/// The link at a place of the text.
fn link_at(links: &[(Range<usize>, Target)], at: usize) -> Option<&Target> {
    links.iter().find(|(r, _)| r.start <= at && at < r.end).map(|(_, to)| to)
}

/// Runs of a text drawn as backgrounds under it (its inline code's, its selection's), in a layer of their own.
fn backgrounds(
    ui: Ui,
    runs: impl Fn() -> Vec<Range<usize>> + 'static,
    laid: RwSignal<Laid>,
    colour: fn(&crate::colors::Colors) -> floem::peniko::Color,
    round: f64,
) -> impl IntoView {
    let t = ui.colors;
    dyn_stack(
        move || {
            let runs = runs();
            let rects = match runs.is_empty() {
                true => Vec::new(),
                false => laid.with(|l| rects(&l.layout, &runs, 0.0)),
            };
            rects.into_iter().enumerate().collect::<Vec<_>>()
        },
        |(n, r): &(usize, Rect)| (*n, [r.x0, r.y0, r.x1, r.y1].map(f64::to_bits)),
        move |(_, r): (usize, Rect)| {
            empty().style(move |s| {
                s.position(Position::Absolute)
                    .inset_left(r.x0)
                    .inset_top(r.y0)
                    .width(r.width())
                    .height(r.height())
                    .border_radius(round)
                    .background(colour(&t.get()))
            })
        },
    )
    .style(|s| s.position(Position::Absolute).inset(0.0))
}

/// A text's code spans' backgrounds and the lines through its struck runs (`~~…~~`), in one layer under its
/// letters: a struck run's letters are the line's colour, so the line shows as drawn through them.
fn marks_layer(ui: Ui, laid: RwSignal<Laid>) -> impl IntoView {
    let t = ui.colors;
    dyn_stack(
        move || {
            laid.with(|l| {
                let mut out: Vec<(Rect, bool)> = Vec::new();
                if !l.marks.is_empty() {
                    out.extend(rects(&l.layout, &l.marks, 0.0).into_iter().map(|r| (r, false)));
                }
                if !l.struck.is_empty() {
                    out.extend(rects(&l.layout, &l.struck, 0.0).into_iter().map(|r| (r, true)));
                }
                out.into_iter().enumerate().collect::<Vec<_>>()
            })
        },
        |(n, (r, struck)): &(usize, (Rect, bool))| (*n, *struck, [r.x0, r.y0, r.x1, r.y1].map(f64::to_bits)),
        move |(_, (r, struck)): (usize, (Rect, bool))| {
            empty().style(move |s| {
                let s = s.position(Position::Absolute).inset_left(r.x0).width(r.width());
                if struck {
                    s.inset_top((r.y0 + r.height() / 2.0).round()).height(1.0).background(t.get().desc)
                } else {
                    s.inset_top(r.y0).height(r.height()).border_radius(3.0).background(t.get().preformat_bg)
                }
            })
        },
    )
    .style(|s| s.position(Position::Absolute).inset(0.0))
}

/// CODE_ARENA_MEMDIAG: a text laid out as a paragraph is, wrapped to `width`.
pub(crate) fn memdiag_layout(ui: Ui, text: &str, width: f32) -> TextLayout {
    let words = Text { text: text.to_string(), ..Default::default() };
    let mut layout = lay_out(&words, &[], &ui.colors.get_untracked(), 13.0, false).0;
    layout.set_size(width, f32::MAX);
    layout
}

/// CODE_ARENA_MEMDIAG: the view of a paragraph with this text, as an answer makes one.
pub(crate) fn memdiag_prose(ui: Ui, text: &str) -> floem::AnyView {
    let words = Text { text: text.to_string(), ..Default::default() };
    prose(ui, move || words.clone(), 13.0, false, None, None).into_any()
}

/// A text laid out on one line with its runs (bold, slanted, code, links in their colour), and where its inline
/// code is.
fn lay_out(
    words: &Text,
    links: &[(Range<usize>, Target)],
    c: &crate::colors::Colors,
    size: f32,
    heading: bool,
) -> (TextLayout, Vec<Range<usize>>) {
    let base = Attrs::new()
        .family(&UI)
        .font_size(size)
        .line_height(LineHeightValue::Px(size * if heading { 1.4 } else { 1.5 }))
        .weight(if heading { *crate::widgets::SEMIBOLD } else { Weight::NORMAL })
        .color(c.fg);
    let mut attrs = AttrsList::new(base);
    let mut marks = Vec::new();
    let linked = |r: &Range<usize>| links.iter().any(|(l, _)| l == r);
    for (range, style) in &words.spans {
        let mut a = base;
        if style.bold {
            a = a.weight(Weight::BOLD);
        }
        if style.italic && *crate::widgets::ITALIC {
            a = a.style(Slant::Italic);
        }
        if style.code {
            a = a.family(&MONO).font_size(size - 1.0).color(c.preformat);
            marks.push(range.clone());
        }
        if style.strike {
            a = a.color(c.desc);
        }
        if style.link || linked(range) {
            a = a.color(c.link);
        }
        attrs.add_span(range.clone(), a);
    }
    let plain = |r: &Range<usize>| !words.spans.iter().any(|(s, _)| s.start < r.end && r.start < s.end);
    for (r, _) in links.iter().filter(|(r, _)| plain(r)) {
        attrs.add_span(r.clone(), base.color(c.link));
    }
    let mut layout = TextLayout::new();
    layout.set_text(&words.text, attrs);
    (layout, marks)
}

/// A block's text with its runs: wrapped to its width, the backgrounds of its inline code drawn under it. Its links
/// open with a click (a citation of a file in the editor, an address in the browser); a drag selects its text, and
/// Ctrl+C copies what is selected.
fn prose(
    ui: Ui,
    words: impl Fn() -> Text + 'static,
    size: f32,
    heading: bool,
    q: Option<Quoting>,
    doc: Option<Rc<Doc>>,
) -> impl IntoView {
    let t = ui.colors;
    let doc_links = doc.clone();
    let laid = create_rw_signal(Laid::default());
    // The width the text is wrapped to, as it was laid out last.
    let width = create_rw_signal(0.0_f64);
    // Laid out when the text, the theme or the project's files change; wrapped again only when the width does.
    let whole = create_rw_signal(Laid::default());
    create_effect(move |_| {
        let (c, words) = (t.get(), words());
        // A document's links are its own (a path read from its folder); an answer's cite the project's files too.
        let links = match &doc_links {
            Some(d) => words.links.iter().filter_map(|(r, href)| Some((r.clone(), (d.target)(href)?))).collect(),
            None => cited(&words, &citations::files(ui)),
        };
        let (layout, marks) = lay_out(&words, &links, &c, size, heading);
        let rtl = crate::bidi::any_rtl_line(&words.text);
        let struck = words.spans.iter().filter(|(_, s)| s.strike).map(|(r, _)| r.clone()).collect();
        whole.set(Laid { layout, marks, links, text: words.text, rtl, struck });
    });
    create_effect(move |_| {
        let width = width.get();
        let mut l = whole.with(Laid::clone);
        if width > 0.0 && (l.rtl || l.layout.size().width > width) {
            l.layout.set_size(width as f32, f32::MAX);
        }
        laid.set(l);
    });
    // What is selected (where it began, where it is now), where the pointer went down, whether it is over a link.
    let selected = create_rw_signal(None::<(usize, usize)>);
    let pressed = create_rw_signal(None::<usize>);
    let over_link = create_rw_signal(false);
    let marks = marks_layer(ui, laid);
    let chosen = move || match selected.get() {
        Some((a, b)) if a != b => std::iter::once(a.min(b)..a.max(b)).collect(),
        _ => Vec::new(),
    };
    let selection = backgrounds(ui, chosen, laid, |c| c.selection, 0.0);
    let text = rich_text(move || laid.with(|l| l.layout.clone()))
        .on_resize(move |r| {
            if width.get_untracked() != r.width() {
                width.set(r.width());
            }
        })
        .style(|s| s.width_full().min_width(0.0));
    let view = stack((marks, selection, text));
    let id = view.id();
    // A selection told to the answer it is in (none: it is gone).
    let held = q.as_ref().map(|q| q.held.clone());
    let tell = move |chose: Option<(usize, usize)>| {
        let Some(q) = &q else { return };
        let picked = chose.filter(|(a, b)| a != b).and_then(|(a, b)| {
            let range = a.min(b)..a.max(b);
            laid.with_untracked(|l| {
                let text = l.text.get(range.clone())?.to_string();
                let rect = rects(&l.layout, &[range], 0.0).into_iter().reduce(|a, b| a.union(b))?;
                Some(Picked { text, view: id, rect })
            })
        });
        (q.picked)(picked);
    };
    let tell = Rc::new(tell);
    let (on_down, on_up, on_lost, on_all) = (tell.clone(), tell.clone(), tell.clone(), tell);
    view.keyboard_navigable()
        .on_event(EventListener::PointerDown, move |e| {
            let Event::PointerDown(p) = e else { return EventPropagation::Continue };
            if !p.button.is_primary() {
                return EventPropagation::Continue;
            }
            id.request_focus();
            id.request_active();
            let (at, _) = laid.with_untracked(|l| offset(&l.layout, p.pos.x, p.pos.y));
            pressed.set(Some(at));
            selected.set(Some((at, at)));
            on_down(None);
            EventPropagation::Stop
        })
        .on_event_cont(EventListener::PointerMove, move |e| {
            let Event::PointerMove(p) = e else { return };
            let (at, inside) = laid.with_untracked(|l| offset(&l.layout, p.pos.x, p.pos.y));
            if let Some(from) = pressed.get_untracked() {
                if selected.get_untracked() != Some((from, at)) {
                    selected.set(Some((from, at)));
                }
            } else {
                let over = inside && laid.with_untracked(|l| link_at(&l.links, at).is_some());
                if over_link.get_untracked() != over {
                    over_link.set(over);
                }
            }
        })
        .on_event(EventListener::PointerUp, move |e| {
            let Event::PointerUp(p) = e else { return EventPropagation::Continue };
            let Some(from) = pressed.get_untracked() else { return EventPropagation::Continue };
            pressed.set(None);
            id.clear_active();
            let (at, inside) = laid.with_untracked(|l| offset(&l.layout, p.pos.x, p.pos.y));
            if at == from {
                selected.set(None);
                if let Some(to) = inside.then(|| laid.with_untracked(|l| link_at(&l.links, at).cloned())).flatten() {
                    match &doc {
                        Some(d) => (d.follow)(&to),
                        None => citations::open(ui, &to),
                    }
                }
            } else {
                on_up(Some((from, at)));
            }
            EventPropagation::Stop
        })
        .on_event_cont(EventListener::FocusLost, move |_| {
            // A press on the selection's toolbar keeps it.
            if held.as_ref().is_some_and(|held| held()) {
                return;
            }
            if selected.get_untracked().is_some() {
                selected.set(None);
                on_lost(None);
            }
        })
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            let m = k.modifiers;
            let command = m.contains(Modifiers::CONTROL) || m.contains(Modifiers::META);
            let letter = |l: &str| matches!(&k.key.logical_key, Key::Character(c) if c.eq_ignore_ascii_case(l));
            if command && letter("c") {
                if let Some((a, b)) = selected.get_untracked().filter(|(a, b)| a != b) {
                    let text = laid.with_untracked(|l| l.text.get(a.min(b)..a.max(b)).map(str::to_string));
                    if let Some(text) = text {
                        let _ = floem::Clipboard::set_contents(text);
                    }
                    return EventPropagation::Stop;
                }
            } else if command && letter("a") {
                let all = (0, laid.with_untracked(|l| l.text.len()));
                selected.set(Some(all));
                on_all(Some(all));
                return EventPropagation::Stop;
            }
            EventPropagation::Continue
        })
        .style(move |s| {
            s.width_full().min_width(0.0).cursor(if over_link.get() { CursorStyle::Pointer } else { CursorStyle::Text })
        })
}

/// Where the runs `marks` are drawn in a text wrapped to `width` (a run that goes over a line's end has a
/// rectangle on each of its lines).
fn rects(layout: &TextLayout, marks: &[Range<usize>], width: f64) -> Vec<Rect> {
    let wrapped;
    let layout = if width > 0.0 && layout.size().width > width {
        let mut l = layout.clone();
        l.set_size(width as f32, f32::MAX);
        wrapped = l;
        &wrapped
    } else {
        layout
    };
    let mut out = Vec::new();
    for run in layout.layout_runs() {
        let base = layout.lines_range().get(run.line_i).map(|r| r.start).unwrap_or(0);
        for mark in marks {
            let within = run.glyphs.iter().filter(|g| base + g.start < mark.end && base + g.end > mark.start);
            let span = within.fold(None, |span: Option<(f32, f32)>, g| {
                Some(span.map_or((g.x, g.x + g.w), |(a, b)| (a.min(g.x), b.max(g.x + g.w))))
            });
            if let Some((left, right)) = span {
                let (top, bottom) = (run.line_top as f64 + 1.0, (run.line_top + run.line_height) as f64 - 1.0);
                out.push(Rect::new(left as f64 - 2.0, top, right as f64 + 2.0, bottom));
            }
        }
    }
    out
}

/// A table's filter box is offered once it has more rows than this.
const FILTER_FROM: usize = 8;

/// The widest a table's column is drawn (its longer cells wrap within it).
const MOST_COLUMN: f64 = 320.0;
/// Where an answer has no more room than this (the PET's card), a table's columns share it, none narrower than
/// [`LEAST_COLUMN`]: scrolling across to read a small table there is worse than its cells on two lines.
const NARROW: f64 = 320.0;
const LEAST_COLUMN: f64 = 72.0;

/// The columns' widths in `room`: as they are where they fit or where there is room enough to scroll in, else those
/// that ask for more than their share cut to one.
fn fitted(widths: &[f64], room: f64) -> Vec<f64> {
    let whole: f64 = widths.iter().sum();
    let few = widths.len() as f64 * LEAST_COLUMN <= room;
    if whole <= room || room <= 0.0 || room > NARROW || !few {
        return widths.to_vec();
    }
    // From the narrowest: one that asks for less than its share of what is left leaves the rest to the others.
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by(|a, b| widths[*a].total_cmp(&widths[*b]));
    let (mut out, mut left) = (widths.to_vec(), room);
    for (n, c) in order.iter().enumerate() {
        let share = (left / (widths.len() - n) as f64).floor();
        out[*c] = widths[*c].min(share);
        left -= out[*c];
    }
    out
}

/// A number, when the whole cell reads as one (`1,204`, `35%`, `$4.20`, `-3`); else none, and the cell sorts as text.
fn cell_number(text: &str) -> Option<f64> {
    let t = text.trim();
    let t = t.strip_prefix(['$', '€', '£', '¥']).unwrap_or(t);
    let t = t.strip_suffix('%').unwrap_or(t).replace(',', "").replace('−', "-");
    let body = t.strip_prefix(['-', '+']).unwrap_or(&t);
    let (whole, power) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (int, frac) = whole.split_once('.').unwrap_or((whole, ""));
    let whole_ok =
        (digits(int) || int.is_empty()) && (frac.is_empty() || digits(frac)) && whole != "." && !whole.is_empty();
    let power_ok = power.is_none_or(|p| digits(p.strip_prefix(['-', '+']).unwrap_or(p)));
    (whole_ok && power_ok).then(|| t.parse::<f64>().ok()).flatten().filter(|n| n.is_finite())
}

/// Text in the order people read it: letters without their case, and the numbers in it as numbers (2 before 10).
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                let order = c.to_lowercase().cmp(d.to_lowercase());
                if order.is_ne() {
                    return order;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// The rows (by their place) in the order of one column: numbers as numbers when both cells are, else text as
/// people read it; empty cells last whichever way it sorts.
fn sort_rows(rows: &[Vec<Text>], column: usize, desc: bool) -> Vec<usize> {
    let cell = |r: usize| rows[r].get(column).map(|c| c.text.trim()).unwrap_or("");
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (cell(a), cell(b));
        match (x.is_empty(), y.is_empty()) {
            (true, true) => return std::cmp::Ordering::Equal,
            (true, false) => return std::cmp::Ordering::Greater,
            (false, true) => return std::cmp::Ordering::Less,
            _ => {}
        }
        let o = match (cell_number(x), cell_number(y)) {
            (Some(m), Some(n)) => m.partial_cmp(&n).unwrap_or(std::cmp::Ordering::Equal),
            _ => natural(x, y),
        };
        if desc { o.reverse() } else { o }
    });
    order
}

/// A header's click: sorted up by a new column, then down, then back to the order written.
fn next_sort(now: Option<(usize, bool)>, column: usize) -> Option<(usize, bool)> {
    match now {
        Some((c, false)) if c == column => Some((column, true)),
        Some((c, true)) if c == column => None,
        _ => Some((column, false)),
    }
}

/// The rows shown: those that hold the words typed (in any cell, case aside), in the order sorted.
fn shown_rows(rows: &[Vec<Text>], sort: Option<(usize, bool)>, filter: &str) -> Vec<usize> {
    let order = match sort {
        Some((column, desc)) => sort_rows(rows, column, desc),
        None => (0..rows.len()).collect(),
    };
    let words = filter.trim().to_lowercase();
    if words.is_empty() {
        return order;
    }
    order.into_iter().filter(|&r| rows[r].iter().any(|c| c.text.to_lowercase().contains(&words))).collect()
}

/// How wide a cell's text is on one line, drawn as it is (a header's in bold).
fn measure(text: &Text, bold: bool, c: &crate::colors::Colors) -> f64 {
    lay_out(text, &[], c, 13.0, bold).0.size().width
}

/// A table as VS Code's chat draws one: its cells in bordered columns as wide as their widest text (to a limit, past
/// which they wrap), the header's text in bold. A header's click sorts by its column (up, down, then as written),
/// and a long table has a box to filter its rows. It scrolls across when it is wider than the answer, but for a narrow
/// one ([`fitted`]).
fn table(
    ui: Ui,
    now: Memo<Option<Rc<Block>>>,
    q: Option<Quoting>,
    doc: Option<Rc<Doc>>,
    defs: Memo<Definitions>,
) -> impl IntoView {
    let t = ui.colors;
    let parts = create_memo(move |_| match now.get().as_deref() {
        Some(Block::Table { head, rows, .. }) => (Rc::new(head.clone()), Rc::new(rows.clone())),
        _ => (Rc::new(Vec::new()), Rc::new(Vec::new())),
    });
    let sort = create_rw_signal(None::<(usize, bool)>);
    let filter = create_rw_signal(String::new());
    // Each text measured once (the table is read again with each piece of an answer).
    let measured = Rc::new(RefCell::new(std::collections::HashMap::<(Text, bool), f64>::new()));
    let asked = create_memo(move |_| {
        let (head, rows) = parts.get();
        let mut m = measured.borrow_mut();
        let c = t.get_untracked();
        let mut width =
            |text: &Text, bold: bool| *m.entry((text.clone(), bold)).or_insert_with(|| measure(text, bold, &c));
        (0..head.len())
            .map(|c| {
                let widest = rows.iter().filter_map(|r| r.get(c)).map(|x| width(x, false)).fold(0.0, f64::max);
                // A header has its sort mark beside it.
                let header = width(&head[c], true) + 20.0;
                (widest.max(header).min(MOST_COLUMN) + 17.0).ceil()
            })
            .collect::<Vec<f64>>()
    });
    let room = create_rw_signal(0.0_f64);
    // The table's own left border has its place too.
    let widths = create_memo(move |_| asked.with(|w| fitted(w, room.get() - 1.0)));
    let scrolls = create_memo(move |_| widths.with(|w| w.iter().sum::<f64>()) > room.get());
    let cell_style = move |s: floem::style::Style, column: usize| {
        let w = widths.with(|w| w.get(column).copied().unwrap_or(60.0));
        s.width(w)
            .min_width(w)
            .padding_horiz(8.0)
            .padding_vert(4.0)
            .border_right(1.0)
            .border_bottom(1.0)
            .border_color(t.get().widget_border)
    };
    let header = dyn_stack(
        move || parts.with(|(head, _)| head.iter().map(|c| c.text.clone()).enumerate().collect::<Vec<_>>()),
        |(n, text): &(usize, String)| (*n, text.clone()),
        move |(n, text): (usize, String)| {
            let mark = move || match sort.get() {
                Some((c, false)) if c == n => "arrow-up",
                Some((c, true)) if c == n => "arrow-down",
                _ => "unfold",
            };
            h_stack((
                label(move || text.clone()).style(|s| s.font_weight(*crate::widgets::SEMIBOLD).min_width(0.0)),
                floem::views::dyn_container(mark, |m| crate::icons::icon(m, 14.0)).style(move |s| {
                    let unsorted = sort.get().is_none_or(|(c, _)| c != n);
                    s.color(t.get().icon).apply_if(unsorted, |s| s.color(t.get().icon.multiply_alpha(0.4)))
                }),
            ))
            .on_click_stop(move |_| sort.update(|s| *s = next_sort(*s, n)))
            .style(move |s| {
                cell_style(s, n).gap(4.0).items_center().line_height(1.5).cursor(CursorStyle::Pointer).selectable(false)
            })
        },
    )
    .style(move |s| s.border_left(1.0).border_top(1.0).border_color(t.get().widget_border));
    let shown = create_memo(move |_| {
        let (_, rows) = parts.get();
        let order = filter.with(|f| sort.with(|s| shown_rows(&rows, *s, f)));
        order.into_iter().map(|r| (r, Rc::new(rows[r].clone()))).collect::<Vec<_>>()
    });
    let body = dyn_stack(
        move || shown.get(),
        |(r, cells): &(usize, Rc<Vec<Text>>)| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            cells.hash(&mut h);
            (*r, h.finish())
        },
        move |(_, cells): (usize, Rc<Vec<Text>>)| {
            let row = (0..cells.len())
                .map(|c| {
                    let words = cells[c].clone();
                    let words = move || {
                        if words.cited.is_empty() {
                            words.clone()
                        } else {
                            defs.with(|d| crate::markdown::resolve(&words, d))
                        }
                    };
                    container(prose(ui, words, 13.0, false, q.clone(), doc.clone())).style(move |s| cell_style(s, c))
                })
                .collect::<Vec<_>>();
            floem::views::h_stack_from_iter(row).style(move |s| s.border_left(1.0).border_color(t.get().widget_border))
        },
    )
    .style(|s| s.flex_col());
    let none = label(move || format!("No rows hold “{}”.", filter.get().trim())).style(move |s| {
        let hidden = filter.with(|f| f.trim().is_empty()) || shown.with(|r| !r.is_empty());
        s.padding(6.0).color(t.get().desc).apply_if(hidden, |s| s.hide())
    });
    let search = h_stack((
        crate::icons::icon("search", 14.0).style(move |s| s.color(t.get().desc)),
        text_input(filter).placeholder("Filter rows").style(move |s| {
            let c = t.get();
            let s =
                s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).font_size(12.0).border(0.0).background(c.input_bg);
            crate::widgets::steady_input(s.color(c.input_fg), c.input_bg, None)
        }),
    ))
    .style(move |s| {
        let c = t.get();
        let few = parts.with(|(_, rows)| rows.len() <= FILTER_FROM);
        s.width(224.0)
            .height(crate::widgets::look::H_LG)
            .gap(6.0)
            .padding_horiz(6.0)
            .margin_bottom(6.0)
            .items_center()
            .border(1.0)
            .border_radius(crate::widgets::look::R_MD)
            .border_color(c.widget_border)
            .background(c.input_bg)
            .apply_if(few, |s| s.hide())
    });
    v_stack((
        search,
        // Its bar lies under the last row, not on it.
        scroll(
            v_stack((header, body)).style(move |s| s.flex_col().apply_if(scrolls.get(), |s| s.padding_bottom(10.0))),
        )
        .style(|s| s.width_full().min_width(0.0)),
        none,
    ))
    .on_resize(move |r| {
        if (room.get_untracked() - r.width()).abs() >= 1.0 {
            room.set(r.width());
        }
    })
    .style(|s| s.width_full().min_width(0.0))
}

/// What Enter in a code block's Save box does.
#[derive(Debug, PartialEq, Eq)]
enum SaveStep {
    /// No path is typed.
    Nothing,
    /// The path is a file of the project already: it is said so first.
    Ask,
    Save,
}

/// What Enter does with the path typed: a file of the project is replaced only once it has been asked about.
fn save_step(path: &str, files: &HashSet<String>, asked: Option<&str>) -> SaveStep {
    let path = path.trim();
    if path.is_empty() {
        SaveStep::Nothing
    } else if citations::known(files, path).is_some() && asked != Some(path) {
        SaveStep::Ask
    } else {
        SaveStep::Save
    }
}

/// The file name a block is saved as when its fence names none: `snippet` with its language's extension.
fn snippet_name(lang: &str) -> String {
    let ext = match lang {
        "rust" | "rs" => "rs",
        "python" | "py" => "py",
        "typescript" | "ts" => "ts",
        "tsx" => "tsx",
        "javascript" | "js" => "js",
        "jsx" => "jsx",
        "sh" | "bash" | "shell" | "zsh" | "console" => "sh",
        "powershell" | "ps1" | "pwsh" => "ps1",
        "csharp" | "cs" | "c#" => "cs",
        "cpp" | "c++" | "cc" => "cpp",
        "c" | "h" => "c",
        "go" | "golang" => "go",
        "java" => "java",
        "kotlin" | "kt" => "kt",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "html" | "xml" | "css" | "scss" | "sql" | "md" | "lua" | "rb" | "php" | "swift" => lang,
        "markdown" => "md",
        "ruby" => "rb",
        _ => "txt",
    };
    format!("snippet.{ext}")
}

/// What a code block's bar says: the file its fence names, else its language, else `text`.
fn code_label(lang: &str, name: &str) -> String {
    [name, lang].into_iter().find(|s| !s.is_empty()).unwrap_or("text").to_string()
}

/// Whether a code block's bar draws its actions' glyphs: while the pointer is over the block or the keys are on one of
/// them, and while Copy says it copied or the path to save to is asked (what was pressed stays in sight).
fn bar_shown(hovered: bool, keys: bool, copied: bool, saving: bool) -> bool {
    hovered || keys || copied || saving
}

/// One of a code block's bar's actions: a 16 px codicon in a 22 px square, with its tooltip.
pub(crate) fn bar_action(
    ui: Ui,
    icon: &'static str,
    tip: impl Fn() -> String + 'static,
    on: impl Fn() + 'static,
) -> impl IntoView {
    let tip = Rc::new(tip);
    tooltip(crate::widgets::action(ui.colors, icon, on), move || {
        let tip = tip.clone();
        label(move || tip())
    })
}

/// One of a code block's own actions on its bar (`bar_action`), its glyph drawn only while the bar's are (`shown`,
/// `bar_shown`): the button stays, as wide and in the tab order (a hidden button would leave it, and a glyph painted
/// clear is drawn black by one renderer), and the keys on it draw the bar's (`keys`).
fn revealed_action(
    ui: Ui,
    icon: &'static str,
    tip: impl Fn() -> String + 'static,
    on: impl Fn() + 'static,
    shown: impl Fn() -> bool + Copy + 'static,
    keys: RwSignal<Option<ViewId>>,
) -> impl IntoView {
    use crate::widgets::look;
    let t = ui.colors;
    let glyph = crate::icons::icon(icon, look::ICON).style(move |s| s.apply_if(!shown(), |s| s.hide()));
    let button = noting_keys(crate::widgets::pressable(container(glyph), on), keys).style(move |s| {
        let c = t.get();
        let hover = c.toolbar_hover;
        let s = s
            .width(look::H_MD)
            .height(look::H_MD)
            .items_center()
            .justify_center()
            .border_radius(look::R_MD)
            .color(c.icon)
            .cursor(CursorStyle::Pointer)
            .apply_if(shown(), |s| {
                s.hover(move |s| s.background(hover)).active(move |s| s.background(look::pressed(hover)))
            });
        look::focus_ring(s, &c)
    });
    let tip = Rc::new(tip);
    tooltip(button, move || {
        let tip = tip.clone();
        label(move || tip())
    })
}

/// A control of a code block's bar that, given the keys, notes it in `keys` while it has them (so the bar draws its
/// actions). Floem tells the view that takes the keys before the one that lost them: only the one noted lets go.
fn noting_keys(view: impl IntoView, keys: RwSignal<Option<ViewId>>) -> impl IntoView {
    let view = view.into_view();
    let me = view.id();
    view.on_event_cont(EventListener::FocusGained, move |_| keys.set(Some(me))).on_event_cont(
        EventListener::FocusLost,
        move |_| {
            if keys.get_untracked() == Some(me) {
                keys.set(None);
            }
        },
    )
}

/// What a painted row is drawn from: its key (another for a row that changed) and its text laid out.
trait Row: 'static {
    fn key(&self) -> u64;
}

/// A row and the colour it is drawn in (a row of another colour is another).
fn keyed(row: u64, colour: floem::peniko::Color) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (row, [colour.r, colour.g, colour.b, colour.a]).hash(&mut h);
    h.finish()
}

impl Row for (Rc<Line>, floem::peniko::Color) {
    fn key(&self) -> u64 {
        keyed(self.0.id, self.1)
    }
}

impl Row for (usize, floem::peniko::Color) {
    fn key(&self) -> u64 {
        keyed(self.0 as u64, self.1)
    }
}

/// A painted row: its key, its text laid out on one line, and laid out to the width it is wrapped to.
struct Laidrow {
    key: u64,
    line: TextLayout,
    /// How wide it is on one line; the width it is wrapped to (none: not wrapped) and laid out so; how high it is.
    wide: f64,
    wrapped_to: Option<f32>,
    wrapped: Option<TextLayout>,
    high: f64,
}

impl Laidrow {
    fn new(key: u64, line: TextLayout) -> Laidrow {
        Laidrow { key, wide: line.size().width, line, wrapped_to: None, wrapped: None, high: 0.0 }
    }
}

/// The rows to paint for `rows`: those kept by their key, the others laid out (only the rows that changed are).
fn kept_rows<T: Row>(old: Vec<Laidrow>, rows: &[T], lay: impl Fn(&T) -> TextLayout) -> Vec<Laidrow> {
    let mut old: std::collections::HashMap<u64, Laidrow> = old.into_iter().map(|r| (r.key, r)).collect();
    rows.iter().map(|r| old.remove(&r.key()).unwrap_or_else(|| Laidrow::new(r.key(), lay(r)))).collect()
}

/// A line laid out again to wrap at `width`.
fn wrapped(line: &TextLayout, width: f32) -> TextLayout {
    let mut l = line.clone();
    l.set_size(width, f32::MAX);
    l
}

/// Each row wrapped by `wrap` to `width` (none: not wrapped), only those wider than it; and the rows' height, each
/// `least` high at least. A row wrapped to that width already is kept as it is.
fn wrap_rows(
    rows: &mut [Laidrow],
    width: Option<f32>,
    least: f64,
    wrap: impl Fn(&TextLayout, f32) -> TextLayout,
) -> f64 {
    let mut height = 0.0;
    for r in rows {
        let to = width.filter(|w| r.wide > f64::from(*w));
        if to != r.wrapped_to || r.high == 0.0 {
            r.wrapped = to.map(|w| wrap(&r.line, w));
            r.wrapped_to = to;
            r.high = r.wrapped.as_ref().unwrap_or(&r.line).size().height.max(least);
        }
        height += r.high;
    }
    height
}

/// Lines wrapped (true) or each on its own line.
struct Wrapped(bool);

/// Rows of text (a code block's lines, their numbers) painted in one view, each laid out once and kept by its key:
/// a block being written lays out its new lines only, and a block of 2000 lines is one view, not 2000.
struct Painted<T: Row> {
    id: ViewId,
    lay: fn(&T) -> TextLayout,
    rows: Vec<Laidrow>,
    /// How high a row is at least, whether they wrap and to what width they are wrapped.
    least: f64,
    wrap: bool,
    width: Option<f32>,
    /// How wide (none: as its place, wrapped) and how high the rows are, for its style.
    size: RwSignal<(Option<f64>, f64)>,
    /// What of it is in view: only the rows there are painted.
    seen: Rect,
}

/// Rows painted from what `rows` gives, each laid out by `lay`.
fn painted<T: Row>(least: f64, lay: fn(&T) -> TextLayout, rows: impl Fn() -> Vec<T> + 'static) -> Painted<T> {
    let id = ViewId::new();
    create_effect(move |_| id.update_state(rows()));
    let size = create_rw_signal((None, 0.0));
    Painted { id, lay, rows: Vec::new(), least, wrap: false, width: None, size, seen: Rect::ZERO }.style(move |s| {
        let (wide, high) = size.get();
        s.height(high).min_height(high).apply_opt(wide, |s, w| s.width(w).min_width(w))
    })
}

impl<T: Row> Painted<T> {
    /// Its rows wrapped to the width given (when they wrap), and its size told to its style.
    fn wrap_to(&mut self) {
        let high = wrap_rows(&mut self.rows, self.width.filter(|_| self.wrap), self.least, wrapped);
        let wide = (!self.wrap).then(|| self.rows.iter().map(|r| r.wide).fold(0.0, f64::max));
        if self.size.get_untracked() != (wide, high) {
            self.size.set((wide, high));
        }
    }
}

impl<T: Row> View for Painted<T> {
    fn id(&self) -> ViewId {
        self.id
    }

    fn update(&mut self, _cx: &mut floem::context::UpdateCx, state: Box<dyn std::any::Any>) {
        match state.downcast::<Vec<T>>() {
            Ok(rows) => self.rows = kept_rows(std::mem::take(&mut self.rows), &rows, self.lay),
            Err(state) => match state.downcast::<Wrapped>() {
                Ok(w) => self.wrap = w.0,
                Err(_) => return,
            },
        }
        self.wrap_to();
        self.id.request_paint();
    }

    fn compute_layout(&mut self, cx: &mut floem::context::ComputeLayoutCx) -> Option<Rect> {
        self.seen = cx.current_viewport();
        // Wrapped again only when the width it is given changes.
        let given = self.id.get_content_rect().width() as f32;
        if self.wrap && self.width != Some(given) && given > 0.0 {
            self.width = Some(given);
            self.wrap_to();
        }
        None
    }

    fn paint(&mut self, cx: &mut floem::context::PaintCx) {
        let mut y = 0.0;
        for r in &self.rows {
            if y > self.seen.y1 {
                break;
            }
            if y + r.high >= self.seen.y0 {
                cx.draw_text(r.wrapped.as_ref().unwrap_or(&r.line), floem::kurbo::Point::new(0.0, y));
            }
            y += r.high;
        }
    }
}

/// A code block's line laid out in the editor's font and its runs' colours: left to right always, a line that
/// would start right to left led by the left-to-right mark.
fn code_line((l, fg): &(Rc<Line>, floem::peniko::Color)) -> TextLayout {
    let base = Attrs::new().family(&MONO).font_size(13.0).line_height(LineHeightValue::Px(18.0)).color(*fg);
    let mut attrs = AttrsList::new(base);
    let (line, shift) = crate::bidi::ltr_line(&l.text);
    for run in &l.runs {
        let mut a = base.color(run.colour);
        if run.bold {
            a = a.weight(Weight::BOLD);
        }
        if run.italic && *crate::widgets::ITALIC {
            a = a.style(Slant::Italic);
        }
        attrs.add_span(run.range.start + shift..run.range.end + shift, a);
    }
    let mut layout = TextLayout::new();
    layout.set_tab_width(4);
    layout.set_text(&line, attrs);
    layout
}

/// A line's number, in its colour.
fn number_line(&(n, colour): &(usize, floem::peniko::Color)) -> TextLayout {
    let attrs = Attrs::new().family(&MONO).font_size(13.0).line_height(LineHeightValue::Px(18.0)).color(colour);
    let mut layout = TextLayout::new();
    layout.set_text(&n.to_string(), AttrsList::new(attrs));
    layout
}

/// A block's line numbers: none while its lines wrap (they are not shown), else one for each of its `count` lines.
fn numbers_of(wrapped: bool, count: usize, colour: floem::peniko::Color) -> Vec<(usize, floem::peniko::Color)> {
    if wrapped { Vec::new() } else { (1..=count).map(|n| (n, colour)).collect() }
}

/// A fenced block as VS Code's chat draws it: the editor's font at 13 px on the editor's background, in a bordered
/// box, coloured by its language's grammar and the theme's token colours. Its bar names it (the file its fence
/// names, or its language) and holds its actions: Open in the editor (for a file of the project), Run in Terminal (a
/// chat's shell block, once written: see [`runnable`]), Wrap Lines (on;
/// off, it scrolls across with its line numbers), Save as a file (a path asked for under the bar), Copy (which says
/// Copied a moment). The actions' glyphs are drawn only under the pointer or the keys (they keep their places and their
/// tab stops), and while Copied or the path is asked. Its lines and their numbers are painted, each laid out once, so a block being written lays out
/// its last line only.
pub(crate) fn code(ui: Ui, lang: &str, name: &str, text: impl Fn() -> String + 'static) -> impl IntoView {
    code_with(ui, lang, name, text, None, None)
}

/// Whether a chat's fenced block is shell the person may run in a terminal: `sh`, `bash`, `zsh` and `shell`, and
/// `console` when no line of it starts with a prompt (`$ `, `# `, `% `, `> `), whose lines are a session's output.
pub(crate) fn runnable(lang: &str, text: &str) -> bool {
    match lang.trim().to_ascii_lowercase().as_str() {
        "sh" | "bash" | "zsh" | "shell" => !text.trim().is_empty(),
        "console" => {
            !text.trim().is_empty()
                && !text.lines().map(str::trim_start).any(|l| {
                    ["$ ", "# ", "% ", "> "].iter().any(|p| l.starts_with(p)) || matches!(l, "$" | "#" | "%" | ">")
                })
        }
        _ => false,
    }
}

/// What a block drawn as a picture (a diagram) adds to its code's box: its actions on the bar (before Copy), the
/// view under the bar (the picture, or what it says of it), and whether that picture stands in the lines' place.
pub(crate) struct Drawing {
    pub actions: AnyView,
    pub over: AnyView,
    pub drawn: Memo<bool>,
}

/// A fenced block's box (see [`code`]), with what a drawing of it adds.
pub(crate) fn code_with(
    ui: Ui,
    lang: &str,
    name: &str,
    text: impl Fn() -> String + 'static,
    drawing: Option<Drawing>,
    runs: Option<Memo<bool>>,
) -> impl IntoView {
    let t = ui.colors;
    let drawn = drawing.as_ref().map(|d| d.drawn);
    let is_drawn = move || drawn.is_some_and(|d| d.get());
    let (actions, over) = match drawing {
        Some(d) => (d.actions, d.over),
        None => (empty().style(|s| s.hide()).into_any(), empty().style(|s| s.hide()).into_any()),
    };
    let text = create_memo(move |_| text());
    let wrap = create_rw_signal(true);
    let copied = create_rw_signal(false);
    let saving = create_rw_signal(false);
    // The bar's actions are drawn under the pointer or the keys, and while what was pressed says so (`bar_shown`).
    let hovered = create_rw_signal(false);
    let keys = create_rw_signal(None::<ViewId>);
    let shown = move || bar_shown(hovered.get(), keys.with(Option::is_some), copied.get(), saving.get());
    // The path asked about (a file of the project already): Enter again replaces it.
    let asked = create_rw_signal(None::<String>);
    let path = create_rw_signal(if name.is_empty() { snippet_name(lang) } else { name.to_string() });
    let kept = Rc::new(RefCell::new(Snippet::new(lang)));
    let lines = painted(18.0, code_line, move || {
        let (tokens, fg) = (ui.tokens.get(), t.get().editor_fg);
        text.with(|text| kept.borrow_mut().lines(text, &tokens)).into_iter().map(|l| (l, fg)).collect()
    });
    let lines_id = lines.id;
    create_effect(move |_| lines_id.update_state(Wrapped(wrap.get())));
    let lines = lines.style(move |s| s.apply_if(wrap.get(), |s| s.width_full().min_width(0.0)));
    // The lines' numbers, while they are not wrapped (a wrapped line would not stand by its number): each shaped
    // once, in the theme's colour (a number of another colour is another), and none before Wrap Lines is first
    // turned off.
    let count = create_memo(move |_| text.with(|t| t.lines().count().max(1)));
    let numbers = painted(18.0, number_line, move || numbers_of(wrap.get(), count.get(), t.get().line_number))
        .style(move |s| s.margin_right(12.0).flex_shrink(0.0_f32).apply_if(wrap.get(), |s| s.hide()));
    let body = h_stack((numbers, scroll(lines).style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)))).style(
        move |s| s.width_full().min_width(0.0).padding_horiz(12.0).padding_vert(8.0).apply_if(is_drawn(), |s| s.hide()),
    );
    let label_text = code_label(lang, name);
    let name = name.to_string();
    let file = create_memo(move |_| {
        let files = citations::files(ui);
        (!name.is_empty()).then(|| citations::known(&files, &name)).flatten()
    });
    let copy = move || {
        let _ = floem::Clipboard::set_contents(text.get_untracked());
        copied.set(true);
        floem::action::exec_after(std::time::Duration::from_millis(1500), move |_| {
            if copied.try_get_untracked() == Some(true) {
                copied.set(false);
            }
        });
    };
    let open = container(revealed_action(
        ui,
        "go-to-file",
        move || format!("Open {} in the editor", file.get().unwrap_or_default()),
        move || {
            if let Some(path) = file.get_untracked() {
                citations::open(ui, &Target::File(citations::Ref { path, ..Default::default() }));
            }
        },
        shown,
        keys,
    ))
    .style(move |s| s.apply_if(file.with(Option::is_none), |s| s.hide()));
    // Pressable, so the keys reach it too. At rest its glyph is left out in a slot that keeps its place, and its word
    // is drawn in the block's own background: the button keeps its width, so nothing on the bar moves.
    let glyphs = container(h_stack((
        crate::icons::icon("copy", 16.0).style(move |s| s.apply_if(copied.get() || !shown(), |s| s.hide())),
        crate::icons::icon("check", 16.0).style(move |s| s.apply_if(!copied.get() || !shown(), |s| s.hide())),
    )))
    .style(|s| s.width(16.0).height(16.0).flex_shrink(0.0_f32));
    let word = label(move || if copied.get() { "Copied" } else { "Copy" })
        .style(move |s| s.apply_if(!shown(), |s| s.color(t.get().editor_bg)));
    let copy_button = noting_keys(crate::widgets::pressable(h_stack((glyphs, word)), copy), keys).style(move |s| {
        let c = t.get();
        let hover = c.toolbar_hover;
        let s = s
            .height(crate::widgets::look::H_MD)
            .padding_horiz(4.0)
            .gap(4.0)
            .items_center()
            .border_radius(crate::widgets::look::R_SM)
            .color(c.icon)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .apply_if(shown(), |s| s.hover(move |s| s.background(hover)));
        crate::widgets::look::focus_ring(s, &c)
    });
    let bar = h_stack((
        label(move || label_text.clone()).style(move |s| {
            s.flex_grow(1.0_f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .text_overflow(TextOverflow::Ellipsis)
                .color(t.get().desc)
        }),
        open,
        // Run: a shell block of the chat run in a new terminal in the working folder, only on the person's press.
        container(revealed_action(
            ui,
            "play",
            || "Run in Terminal".into(),
            move || {
                if runs.is_some_and(|r| r.get_untracked())
                    && let Some(send) = ui.out.get_untracked()
                {
                    crate::terminal::run_text(ui, &send, &text.get_untracked());
                }
            },
            shown,
            keys,
        ))
        .style(move |s| s.apply_if(!runs.is_some_and(|r| r.get()), |s| s.hide())),
        actions,
        container(revealed_action(
            ui,
            "word-wrap",
            move || if wrap.get() { "Do Not Wrap Lines".into() } else { "Wrap Lines".into() },
            move || wrap.update(|w| *w = !*w),
            shown,
            keys,
        ))
        .style(move |s| s.apply_if(is_drawn(), |s| s.hide())),
        // The PET's own process has no project to save it into.
        container(revealed_action(
            ui,
            "save",
            || "Save as a File...".into(),
            move || saving.update(|s| *s = !*s),
            shown,
            keys,
        ))
        .style(|s| s.apply_if(crate::pet::face::is_card(), |s| s.hide())),
        copy_button,
    ))
    .style(move |s| {
        s.width_full()
            .height(crate::widgets::look::H_LG)
            .padding_left(12.0)
            .padding_right(4.0)
            .gap(2.0)
            .items_center()
            .font_size(12.0)
            .border_bottom(1.0)
            .border_color(t.get().widget_border)
            .selectable(false)
    });
    // The path asked for under the bar, made only while it is asked (most blocks are never saved).
    let save_row = move || {
        let input = text_input(path);
        input.id().request_focus();
        save_as(ui, input, path, asked, saving, text)
    };
    let ask =
        dyn_container(move || saving.get(), move |on| if on { save_row().into_any() } else { empty().into_any() })
            .style(|s| s.width_full());
    let boxed = v_stack((bar, ask, over, body))
        .on_event_cont(EventListener::PointerEnter, move |_| hovered.set(true))
        .on_event_cont(EventListener::PointerLeave, move |_| hovered.set(false))
        .style(move |s| {
            let c = t.get();
            s.width_full()
                .min_width(0.0)
                .border(1.0)
                .border_color(c.widget_border)
                .border_radius(crate::widgets::look::R_LG)
                .background(c.editor_bg)
        });
    // Its own menu, not its message's.
    let at = boxed.id();
    boxed.on_secondary_click_stop(move |e| {
        let menu = code_menu(
            ui,
            text.get_untracked(),
            move || saving.set(true),
            move || wrap.update(|w| *w = !*w),
            wrap.get_untracked(),
        );
        crate::widgets::popup::open(ui, crate::widgets::popup::At::pointer(at, e), menu);
    })
}

/// A code block's 'Save as' row: the path typed (Enter saves, and again replaces a file there; Escape closes it).
fn save_as(
    ui: Ui,
    input: floem::views::TextInput,
    path: RwSignal<String>,
    asked: RwSignal<Option<String>>,
    saving: RwSignal<bool>,
    text: Memo<String>,
) -> impl IntoView {
    let t = ui.colors;
    let input = input
        .placeholder("Path in the project")
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            match &k.key.logical_key {
                Key::Named(NamedKey::Enter) => {
                    let to = path.get_untracked();
                    let files = citations::files(ui);
                    match asked.with_untracked(|a| save_step(&to, &files, a.as_deref())) {
                        SaveStep::Nothing => {}
                        SaveStep::Ask => asked.set(Some(to.trim().to_string())),
                        SaveStep::Save => {
                            citations::save(&to, &text.get_untracked());
                            asked.set(None);
                            saving.set(false);
                        }
                    }
                }
                Key::Named(NamedKey::Escape) => saving.set(false),
                _ => {}
            }
            // No key goes on to the workbench's own while a path is typed.
            EventPropagation::Stop
        })
        .style(move |s| {
            let c = t.get();
            let s = s
                .width_full()
                .height(crate::widgets::look::H_LG)
                .padding_horiz(6.0)
                .font_size(13.0)
                .border(1.0)
                .border_radius(crate::widgets::look::R_MD)
                .border_color(c.focus)
                .background(c.input_bg)
                .color(c.input_fg);
            crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
        });
    let warning = label(move || format!("{} is there already: press Enter again to replace it.", path.get().trim()))
        .style(move |s| {
            let shown = asked.with(|a| a.as_deref() == Some(path.with(|p| p.trim().to_string()).as_str()));
            s.width_full().color(t.get().warning).apply_if(!shown, |s| s.hide())
        });
    v_stack((
        h_stack((label(|| "Save as").style(move |s| s.color(t.get().desc).selectable(false)), input))
            .style(|s| s.width_full().gap(8.0).items_center()),
        warning,
    ))
    .style(move |s| {
        s.width_full()
            .gap(8.0)
            .items_center()
            .padding_horiz(12.0)
            .padding_vert(6.0)
            .font_size(12.0)
            .border_bottom(1.0)
            .border_color(t.get().widget_border)
    })
}

/// A code block's menu, as VS Code's chat: Copy, Insert at Cursor (dimmed with no editor), Save as a File...,
/// then Wrap Lines (checked while its lines wrap).
pub fn code_menu(
    ui: Ui,
    text: String,
    save: impl Fn() + 'static,
    wrap: impl Fn() + 'static,
    wrapped: bool,
) -> Vec<crate::widgets::popup::Item> {
    use crate::widgets::popup::{self, entry};
    let inserted = text.clone();
    vec![
        entry("Copy", move || popup::copy(ui, text.clone())).into(),
        entry("Insert at Cursor", move || crate::editor::editing::insert_at_cursor(ui, &inserted))
            .enabled(crate::editor::editing::has_editor(ui))
            .into(),
        entry("Save as a File...", save).enabled(!crate::pet::face::is_card()).into(),
        popup::line(),
        entry("Wrap Lines", wrap).checked(wrapped).into(),
    ]
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: crate::state::Ui, _send: &crate::state::Send) {}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: crate::state::Ui, _m: &serde_json::Value, _send: &crate::state::Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::inline;

    fn code(id: u64, text: &str, colour: floem::peniko::Color) -> (Rc<Line>, floem::peniko::Color) {
        (Rc::new(Line { id, text: text.into(), runs: Vec::new() }), colour)
    }

    #[test]
    fn a_code_blocks_actions_are_drawn_under_the_pointer_or_the_keys_and_while_copied_or_saving() {
        assert!(!bar_shown(false, false, false, false), "at rest the bar shows its label only");
        assert!(bar_shown(true, false, false, false));
        assert!(bar_shown(false, true, false, false));
        assert!(bar_shown(false, false, true, false));
        assert!(bar_shown(false, false, false, true));
    }

    #[test]
    fn the_keys_reach_each_action_of_a_code_blocks_bar_at_rest() {
        fn reached(id: ViewId) -> usize {
            usize::from(id.asked_tab_focus()) + id.children().into_iter().map(reached).sum::<usize>()
        }
        let block = code_with(Ui::new(), "rust", "", || "fn main() {}".into(), None, None).into_view();
        // Open in the editor, Run in Terminal, Wrap Lines, Save and Copy: each stays in the tab order with its glyph
        // not drawn.
        assert_eq!(reached(block.id()), 5);
    }

    #[test]
    fn a_code_blocks_rows_are_laid_out_once_each_and_a_new_line_alone_is_laid_out() {
        let fg = floem::peniko::Color::WHITE;
        let laid = std::cell::Cell::new(0);
        let lay = |r: &(Rc<Line>, floem::peniko::Color)| {
            laid.set(laid.get() + 1);
            code_line(r)
        };
        let rows = kept_rows(Vec::new(), &[code(1, "fn main() {", fg), code(2, "    hi();", fg)], lay);
        assert_eq!(laid.get(), 2);
        // The block grows by a line: the two before are kept, the new one alone is laid out.
        let rows = kept_rows(rows, &[code(1, "fn main() {", fg), code(2, "    hi();", fg), code(3, "}", fg)], lay);
        assert_eq!((laid.get(), rows.len()), (3, 3));
        // Its last line changed (another number): only it again. The theme's colour changed: all again.
        let rows = kept_rows(rows, &[code(1, "fn main() {", fg), code(2, "    hi();", fg), code(4, "} //", fg)], lay);
        assert_eq!(laid.get(), 4);
        let red = floem::peniko::Color::rgb8(200, 0, 0);
        kept_rows(rows, &[code(1, "x", red), code(2, "x", red), code(4, "x", red)], lay);
        assert_eq!(laid.get(), 7);
        assert_ne!((1, fg).key(), (1, red).key());
    }

    #[test]
    fn a_blocks_line_numbers_are_laid_out_only_once_its_lines_no_longer_wrap() {
        let fg = floem::peniko::Color::WHITE;
        assert!(numbers_of(true, 300, fg).is_empty(), "wrapped (the default): no number is shaped");
        assert_eq!(numbers_of(false, 3, fg), [(1, fg), (2, fg), (3, fg)]);
    }

    #[test]
    fn painted_rows_unwrapped_are_a_line_each_an_empty_one_as_high_as_the_others() {
        let fg = floem::peniko::Color::WHITE;
        let mut rows =
            kept_rows(Vec::new(), &[code(1, "fn main() {}", fg), code(2, "", fg), code(3, "}", fg)], code_line);
        assert_eq!(wrap_rows(&mut rows, None, 18.0, wrapped), 54.0);
        assert!(rows.iter().all(|r| r.wrapped.is_none()));
    }

    #[test]
    fn only_rows_wider_than_their_place_are_wrapped_and_each_once_for_a_width() {
        // (Shaping needs a font, which the build has not: the rows' widths are given, the wrap counted. The
        // off-screen drive narrows a block to see it wrap.)
        let rows = |wides: &[f64]| -> Vec<Laidrow> {
            wides
                .iter()
                .enumerate()
                .map(|(n, w)| Laidrow { wide: *w, ..Laidrow::new(n as u64, TextLayout::new()) })
                .collect()
        };
        let done = std::cell::Cell::new(0);
        let wrap = |l: &TextLayout, _: f32| {
            done.set(done.get() + 1);
            l.clone()
        };
        let mut r = rows(&[500.0, 100.0, 450.0]);
        wrap_rows(&mut r, Some(300.0), 18.0, wrap);
        assert_eq!(done.get(), 2, "the two wider than 300");
        assert_eq!(r.iter().map(|r| r.wrapped_to).collect::<Vec<_>>(), [Some(300.0), None, Some(300.0)]);
        // A line comes (a block being written): only it is laid out, and wrapped if it must be.
        r.extend(rows(&[600.0]));
        wrap_rows(&mut r, Some(300.0), 18.0, wrap);
        assert_eq!(done.get(), 3);
        // Another width: those wider again; unwrapped: none.
        wrap_rows(&mut r, Some(480.0), 18.0, wrap);
        assert_eq!(done.get(), 5);
        wrap_rows(&mut r, None, 18.0, wrap);
        assert_eq!(done.get(), 5);
        assert!(r.iter().all(|r| r.wrapped.is_none()));
    }

    #[test]
    fn a_block_that_grows_keeps_its_view_and_another_kind_does_not() {
        let para = |s| Block::Paragraph(inline(s));
        assert_eq!(shape(&para("a")), shape(&para("a longer one")));
        let quoted = |b: Block| Block::Within { quote: 1, callout: None, list: 0, block: Box::new(b) };
        assert_ne!(shape(&para("a")), shape(&quoted(para("a"))));
        assert_eq!(shape(&quoted(para("a"))), shape(&quoted(para("a b"))));
        assert_ne!(
            shape(&quoted(para("a"))),
            shape(&Block::Within { quote: 2, callout: None, list: 0, block: Box::new(para("a")) })
        );
        let code = |lang: &str, text: &str| Block::Code {
            lang: lang.into(),
            name: String::new(),
            text: text.into(),
            closed: true,
        };
        assert_eq!(shape(&code("rust", "fn")), shape(&code("rust", "fn main() {}")));
        assert_ne!(shape(&code("rust", "fn")), shape(&code("sh", "fn")));
        assert_ne!(shape(&Block::Heading(1, inline("a"))), shape(&Block::Heading(2, inline("a"))));
        assert_ne!(shape(&para("![a](a.png)")), shape(&para("![a](b.png)")), "a picture changed is drawn again");
    }

    #[test]
    fn a_paragraph_of_pictures_alone_is_drawn_as_them() {
        let both = vec![("a.png".to_string(), "one".to_string()), ("b.svg".to_string(), "b.svg".to_string())];
        assert_eq!(pictures_only(&inline("![one](a.png) ![](b.svg)")), Some(both));
        assert_eq!(pictures_only(&inline("See ![one](a.png)")), None, "words beside it: a paragraph");
        assert_eq!(pictures_only(&inline("[one](a.png)")), None, "a link is no picture");
    }

    fn rows(cells: &[&[&str]]) -> Vec<Vec<Text>> {
        cells.iter().map(|r| r.iter().map(|c| inline(c)).collect()).collect()
    }

    #[test]
    fn a_tables_columns_share_a_narrow_place_and_are_left_as_they_are_elsewhere() {
        let asks = [130.0, 100.0, 220.0];
        assert_eq!(fitted(&asks, 298.0), [99.0, 99.0, 100.0]);
        // One that asks for little keeps it, and the others have the rest.
        assert_eq!(fitted(&[40.0, 200.0, 220.0], 298.0), [40.0, 129.0, 129.0]);
        assert_eq!(fitted(&[90.0, 90.0], 298.0), [90.0, 90.0], "it fits");
        assert_eq!(fitted(&asks, 400.0), asks, "room enough: it scrolls");
        let many = [100.0; 6];
        assert_eq!(fitted(&many, 298.0), many, "too many to be read in a sixth of it");
        assert_eq!(fitted(&asks, 0.0), asks, "not laid out yet");
    }

    #[test]
    fn a_tables_numbers_sort_as_numbers_its_words_as_people_read_them_and_empty_cells_last() {
        assert_eq!(cell_number("1,204"), Some(1204.0));
        assert_eq!(cell_number("35%"), Some(35.0));
        assert_eq!(cell_number("$4.20"), Some(4.2));
        assert_eq!(cell_number("−3"), Some(-3.0));
        assert_eq!(cell_number("1e3"), Some(1000.0));
        for not in ["", "v2", "1.2.3", "-", ".", "12 ms", "inf", "NaN"] {
            assert_eq!(cell_number(not), None, "{not}");
        }
        let r = rows(&[&["a10", "10"], &["a2", "9"], &["", "100"], &["B1", ""]]);
        assert_eq!(sort_rows(&r, 0, false), [1, 0, 3, 2]);
        assert_eq!(sort_rows(&r, 0, true), [3, 0, 1, 2], "reversed, the empty cell still last");
        assert_eq!(sort_rows(&r, 1, false), [1, 0, 2, 3]);
        assert_eq!(sort_rows(&r, 1, true), [2, 0, 1, 3]);
    }

    #[test]
    fn a_header_sorts_up_then_down_then_as_written_and_the_filter_keeps_the_rows_that_hold_it() {
        assert_eq!(next_sort(None, 1), Some((1, false)));
        assert_eq!(next_sort(Some((1, false)), 1), Some((1, true)));
        assert_eq!(next_sort(Some((1, true)), 1), None);
        assert_eq!(next_sort(Some((1, true)), 0), Some((0, false)));
        let r = rows(&[&["main.rs", "3"], &["Lib.rs", "1"], &["readme", "2"]]);
        assert_eq!(shown_rows(&r, None, ""), [0, 1, 2]);
        assert_eq!(shown_rows(&r, Some((1, false)), " "), [1, 2, 0]);
        assert_eq!(shown_rows(&r, Some((1, true)), "RS"), [0, 1]);
        assert!(shown_rows(&r, None, "nothing").is_empty());
    }

    #[test]
    fn a_code_block_is_named_by_its_file_else_its_language_and_saved_by_its_extension() {
        assert_eq!(code_label("ts", "src/app.ts"), "src/app.ts");
        assert_eq!(code_label("rust", ""), "rust");
        assert_eq!(code_label("", ""), "text");
        assert_eq!(snippet_name("python"), "snippet.py");
        assert_eq!(snippet_name("css"), "snippet.css");
        assert_eq!(snippet_name("brainfuck"), "snippet.txt");
        let files: HashSet<String> = ["src/app.ts".to_string()].into();
        assert_eq!(save_step("  ", &files, None), SaveStep::Nothing);
        assert_eq!(save_step("new.ts", &files, None), SaveStep::Save);
        assert_eq!(save_step("src/app.ts", &files, None), SaveStep::Ask, "a file there is not replaced unasked");
        assert_eq!(save_step("src/app.ts", &files, Some("other.ts")), SaveStep::Ask);
        assert_eq!(save_step(" src/app.ts", &files, Some("src/app.ts")), SaveStep::Save);
    }

    #[test]
    fn an_answers_links_and_the_projects_files_it_cites_lead_where_they_say() {
        let files: HashSet<String> = ["src/app.ts", "README.md"].map(String::from).into();
        let words =
            inline("Open `src/app.ts:12`, see README.md and [docs](https://x.dev), not `other.ts` or [x](#top).");
        let links: Vec<(&str, Target)> =
            cited(&words, &files).into_iter().map(|(r, to)| (&words.text[r], to)).collect();
        let file = |path: &str, line| Target::File(citations::Ref { path: path.into(), line, ..Default::default() });
        assert_eq!(
            links,
            [
                ("src/app.ts:12", file("src/app.ts", Some(12))),
                ("README.md", file("README.md", None)),
                ("docs", Target::Web("https://x.dev".into())),
            ]
        );
        // Before the files are listed, only its own links lead anywhere.
        assert_eq!(cited(&words, &HashSet::new()).len(), 1);
        let to = links.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>();
        let ranges: Vec<(Range<usize>, Target)> = cited(&words, &files);
        assert_eq!(link_at(&ranges, ranges[0].0.start), Some(&to[0]));
        assert_eq!(link_at(&ranges, ranges[0].0.end), None);
    }

    #[test]
    fn inline_codes_background_is_under_its_letters_on_each_line_it_is_on() {
        // Drawn in the one font every machine has here: the window's own icons.
        crate::icons::load();
        let family: Vec<FamilyOwned> = FamilyOwned::parse_list("codicon").collect();
        let word = crate::icons::char_of("check").to_string().repeat(4);
        let text = [word.as_str(); 3].concat();
        let mark = word.len()..word.len() * 2;
        let mut layout = TextLayout::new();
        layout.set_text(&text, AttrsList::new(Attrs::new().family(&family).font_size(16.0)));
        let whole = layout.size().width;
        let one = rects(&layout, std::slice::from_ref(&mark), 0.0);
        assert_eq!(one.len(), 1, "on one line, one rectangle");
        assert!(one[0].x0 > 0.0 && one[0].x1 < whole && one[0].width() > whole / 4.0);
        // Wrapped within the code, it is on two lines.
        let two = rects(&layout, std::slice::from_ref(&mark), whole / 2.0 + 1.0);
        assert_eq!(two.len(), 2);
        assert!(two[1].y0 > two[0].y0);
    }

    #[test]
    fn only_a_shell_block_with_no_prompts_may_be_run() {
        for (lang, text) in
            [("bash", "npm test"), ("sh", "ls"), ("ZSH", "a\nb"), ("shell", "x"), ("console", "make\nmake install")]
        {
            assert!(runnable(lang, text), "{lang}");
        }
        for (lang, text) in [
            ("console", "$ make\nbuilt"),
            ("console", "# apt install x"),
            ("python", "print(1)"),
            ("", "ls"),
            ("powershell", "dir"),
            ("bash", "  \n"),
        ] {
            assert!(!runnable(lang, text), "{lang}: {text}");
        }
    }

    #[test]
    fn a_code_blocks_menu_copies_it_and_inserts_it_at_the_editors_carets() {
        // A font for the editor's lines to be laid out in.
        crate::icons::load();
        use crate::widgets::popup;
        let ui = Ui::new();
        let menu = || code_menu(ui, "let x = 1;".into(), || {}, || {}, true);
        assert_eq!(
            popup::said(&menu()),
            ["Copy", "Insert at Cursor (dimmed)", "Save as a File...", "-", "✓ Wrap Lines"],
            "no editor to insert into"
        );
        popup::choose(&menu(), "Copy");
        assert_eq!(popup::copied().as_deref(), Some("let x = 1;"));
        let ed = floem::views::text_editor("fn a() {\n    \n}\n");
        let editor = ed.editor().clone();
        editor.cursor.update(|c| c.set_insert(floem::views::editor::core::selection::Selection::caret(13)));
        ui.live.set(Some(("src/a.rs".into(), editor.clone())));
        popup::choose(&menu(), "Insert at Cursor");
        assert_eq!(editor.text().to_string(), "fn a() {\n    let x = 1;\n}\n");
        assert_eq!(editor.cursor.with_untracked(|c| c.offset()), 23, "the caret after what was put in");
    }

    /// The fake model's answer, as "wstream" repeats it.
    const MIX: &str = "## What I found\n\nThe folder holds **two files** and a `src/` folder. Here is the entry point:\n\n\
                       ```rust\nfn main() {\n    println!(\"hello\");\n}\n```\n\n- `notes.txt` says the answer is 42\n\
                       - `src/main.rs` prints a greeting\n\nTell me what to change next.\n\n";

    /// What the blocks `r` of `blocks` weigh.
    fn weighs(blocks: Memo<Vec<Rc<Block>>>, r: Range<usize>) -> usize {
        blocks.with_untracked(|b| b[r].iter().map(|b| crate::markdown::weight(b)).sum())
    }

    #[test]
    fn a_window_keeps_the_last_blocks_within_the_most_while_followed_and_lets_nothing_read_go_while_read_back() {
        let most = 10_000;
        // Paragraphs (300) and every sixth a small code block (900).
        let w = |n: usize| if n % 6 == 5 { 900 } else { 300 };
        let mut win = Window::new(1, true, most, w);
        let (mut from, mut moves) = (0, 0);
        for len in 2..=3000 {
            win = win.next(len, true, most, w);
            let r = win.range(len);
            assert_eq!(r.end, len, "followed: built to the end");
            assert!(r.clone().map(w).sum::<usize>() <= most + most / 4 + 900, "{r:?} at {len}");
            assert!(r.start >= from, "the window goes only down");
            moves += usize::from(r.start > from);
            from = r.start;
        }
        // Some at a time: far fewer moves than blocks.
        assert!(from > 2900, "drawn from {from}");
        assert!(moves * 4 < from, "{moves} moves for {from} blocks let go");
        // Read back: nothing built goes; what comes is built up to half the most more, then kept.
        let read = win.range(3000);
        let mut held = None;
        for len in 3001..=4000 {
            win = win.next(len, false, most, w);
            let r = win.range(len);
            assert_eq!(r.start, read.start, "nothing above goes");
            assert!(r.end >= read.end, "nothing read goes");
            if r.end < len {
                held.get_or_insert(r.end);
                assert_eq!(Some(r.end), held, "kept from where it was held");
            }
        }
        let held = held.expect("held once past the most");
        assert!(held < 3100, "held at {held}");
        assert!((read.start..held).map(w).sum::<usize>() <= most + most / 2 + 2 * 900);
        // 'Show' builds the blocks before, the most again.
        let shown = win.earlier(most, w);
        assert!(shown.from < read.start && (shown.from..read.start).map(w).sum::<usize>() <= most);
        // Read at its end again: its last blocks within the most, built at once.
        win = shown.next(4000, true, most, w);
        assert_eq!(win.range(4000), last_within(4000, most, w)..4000);
        // The text said again, shorter: its last blocks.
        assert_eq!(win.next(10, true, most, w).range(10), 0..10);
        // A block heavier than the most is built all the same.
        assert_eq!(Window::new(3, true, 100, |_| 500).range(3), 2..3);
        assert_eq!(Window::new(0, true, 100, |_| 500).range(0), 0..0);
    }

    #[test]
    fn an_answer_streamed_by_the_word_builds_views_for_its_last_blocks_only_and_keeps_what_is_read_back() {
        let text = create_rw_signal(String::new());
        let blocks = blocks_of(text);
        let follows = create_rw_signal(true);
        let backs = Rc::new(std::cell::Cell::new(0));
        let back = backs.clone();
        let most = 16 * 1024;
        let cap =
            Cap { most, follows: Rc::new(move || follows.get()), read_back: Rc::new(move || back.set(back.get() + 1)) };
        let dropped = Rc::new(std::cell::Cell::new(0));
        let d = dropped.clone();
        let at = Rc::new(std::cell::Cell::new(None::<usize>));
        let tell: Rc<dyn Fn(Option<Picked>)> = Rc::new(move |p| d.set(d.get() + usize::from(p.is_none())));
        let window = windowed(blocks, &cap, Some((tell, at.clone())));
        let stream = |times: usize| {
            for _ in 0..times {
                for w in MIX.split_inclusive(' ') {
                    text.update(|t| t.push_str(w));
                }
            }
        };
        let mut heaviest = 0;
        for _ in 0..40 {
            stream(5);
            let len = blocks.with_untracked(Vec::len);
            let r = window.get_untracked().range(len);
            assert_eq!(r.end, len);
            heaviest = heaviest.max(weighs(blocks, r));
        }
        let len = blocks.with_untracked(Vec::len);
        assert!(len > 1000, "{len} blocks");
        let all = weighs(blocks, 0..len);
        assert!(heaviest <= most + most / 4 + 1200, "{heaviest} built of {all}");
        assert_eq!(dropped.get(), 0, "nothing picked, nothing told");
        // Words picked in the last block built stay picked while the window moves down past others.
        let moved = |from: usize| {
            for _ in 0..200 {
                if window.get_untracked().from > from {
                    return true;
                }
                stream(1);
            }
            false
        };
        at.set(Some(len - 1));
        assert!(moved(window.get_untracked().from));
        assert_eq!((at.get(), dropped.get()), (Some(len - 1), 0), "its block is still built");
        // Picked in the first block built: told none once that block is let go.
        let first = window.get_untracked().from;
        at.set(Some(first));
        assert!(moved(first));
        assert_eq!((at.get(), dropped.get()), (None, 1));
        let len = blocks.with_untracked(Vec::len);
        // Scrolled up: what was built stays, those that come are built up to half the most more, then kept.
        follows.set(false);
        let read = window.get_untracked().range(len);
        stream(100);
        let len = blocks.with_untracked(Vec::len);
        let r = window.get_untracked().range(len);
        assert_eq!(r.start, read.start);
        assert!(r.end >= read.end && r.end < len, "{r:?} of {len}");
        assert!(weighs(blocks, r.clone()) <= most + most / 2 + 1200);
        // Back at the end: the last blocks within the most.
        follows.set(true);
        let r = window.get_untracked().range(len);
        assert_eq!(r.end, len);
        assert!(weighs(blocks, r) <= most);
        assert_eq!(backs.get(), 0, "only 'Show' reads back");
        // The text said again shorter: words picked in a block it no longer has are told none.
        at.set(Some(len - 1));
        text.set(MIX.to_string());
        assert_eq!((at.get(), dropped.get()), (None, 2));
    }

    #[test]
    fn a_long_answer_is_drawn_from_its_last_blocks_under_a_row_for_the_earlier_ones_and_its_words_stay_whole() {
        let ui = Ui::new();
        let whole = MIX.repeat(400);
        let text = create_rw_signal(whole.clone());
        let follows = create_rw_signal(true);
        let cap = Cap {
            most: 16 * 1024,
            follows: Rc::new(move || follows.get()),
            read_back: Rc::new(move || follows.set(false)),
        };
        let blocks = blocks_of(text);
        let window = windowed(blocks, &cap, None);
        let view = answer_quoting(ui, text, None, Some(cap)).into_view();
        assert_eq!(view.id().children().len(), 2, "the row, then the blocks");
        let (from, until) = window.with_untracked(|w| (w.from, w.until));
        let built = blocks.with_untracked(|b| in_window(b, from, until));
        let all = crate::markdown::parse(&whole).len();
        assert!(built.len() > 10 && built.len() * 20 < all, "{} of {all} blocks built", built.len());
        // The last blocks, each by its place in the answer (so a block keeps its view as the window moves).
        assert_eq!(built.last().map(|(n, _)| *n), Some(all - 1));
        assert_eq!(built[0].0, from);
        assert_eq!(from, all - built.len());
        // 'Show' builds as many again before them, and the thread is read back.
        let shown =
            window.get_untracked().earlier(16 * 1024, |n| blocks.with_untracked(|b| crate::markdown::weight(&b[n])));
        assert!(shown.from < from && from - shown.from > built.len() / 2);
        // What is not built is still the answer's: copied, quoted, sent again whole.
        assert_eq!(text.get_untracked(), whole);
    }
}
