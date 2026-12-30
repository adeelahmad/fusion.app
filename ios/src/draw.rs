//! Each [`Block`] of a screen as views. Nothing here knows what a screen is for: `rust/phone` decides what's on it.

use std::ptr::NonNull;

use block2::RcBlock;
use dispatch2::MainThreadBound;
use fusion_phone::page::{Act, Block, Button, Chip, Field, Go, Lead, Picture, Row, Span, Tile};
use objc2::rc::{Retained, Weak};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, sel};
use objc2_core_foundation::CGFloat;
use objc2_foundation::{NSArray, NSMutableAttributedString, NSRange};
use objc2_ui_kit::{
    NSBackgroundColorAttributeName, NSDirectionalEdgeInsets, NSFontAttributeName,
    NSForegroundColorAttributeName, NSLayoutConstraint, NSObjectUIAccessibility, NSTextAlignment,
    UIAccessibilityTraitButton, UIAccessibilityTraitHeader, UIAccessibilityTraitSelected,
    UIAccessibilityTraitStaticText, UIAccessibilityTraits, UIAction, UIButton,
    UIButtonConfiguration, UIButtonConfigurationCornerStyle, UIColor,
    UIContentSizeCategoryAdjusting, UIControl, UIControlEvents, UIDevice, UIFont, UIFontMetrics,
    UIImage, UIImageSymbolConfiguration, UIImageSymbolWeight, UIImageView, UILabel,
    UILayoutConstraintAxis, UIMenu, UIMenuElement, UIProgressView, UIReturnKeyType, UIScrollView,
    UIStackView, UIStackViewAlignment, UIStackViewDistribution, UITextAutocapitalizationType,
    UITextBorderStyle, UITextField, UITextFieldViewMode, UITraitEnvironment, UIUserInterfaceIdiom,
    UIView, UIViewContentMode,
};

use crate::page::PageView;
use crate::platform::{ns, set_text_trait, to_main};
use crate::{game, media, theme};

/// The least a finger needs.
pub const TOUCH: CGFloat = 44.0;

pub fn stack(vertical: bool, gap: CGFloat, mtm: MainThreadMarker) -> Retained<UIStackView> {
    let s = UIStackView::new(mtm);
    s.setAxis(if vertical {
        UILayoutConstraintAxis::Vertical
    } else {
        UILayoutConstraintAxis::Horizontal
    });
    s.setSpacing(gap);
    s.setTranslatesAutoresizingMaskIntoConstraints(false);
    s
}

/// How hard `v` holds on to the width its words need: beside others, the least gives way first.
pub fn give(v: &UIView, how: f32) {
    let across = UILayoutConstraintAxis::Horizontal;
    v.setContentHuggingPriority_forAxis(how, across);
    v.setContentCompressionResistancePriority_forAxis(how, across);
}

/// `inner` fills `outer`, this far from its edges.
pub fn fill(outer: &UIView, inner: &UIView, across: CGFloat, down: CGFloat) {
    inner.setTranslatesAutoresizingMaskIntoConstraints(false);
    outer.addSubview(inner);
    NSLayoutConstraint::activateConstraints(
        &NSArray::from_retained_slice(&[
            inner
                .topAnchor()
                .constraintEqualToAnchor_constant(&outer.topAnchor(), down),
            inner
                .bottomAnchor()
                .constraintEqualToAnchor_constant(&outer.bottomAnchor(), -down),
            inner
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&outer.leadingAnchor(), across),
            inner
                .trailingAnchor()
                .constraintEqualToAnchor_constant(&outer.trailingAnchor(), -across),
        ]),
        outer.mtm(),
    );
}

pub fn sized(v: &UIView, width: Option<CGFloat>, height: Option<CGFloat>) {
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    if let Some(w) = width {
        v.widthAnchor().constraintEqualToConstant(w).setActive(true);
    }
    if let Some(h) = height {
        v.heightAnchor()
            .constraintEqualToConstant(h)
            .setActive(true);
    }
}

/// A rounded box with a line around it. (Two views rather than a layer's border: a border's color doesn't follow
/// light and dark.) What's in it goes in the second.
pub fn boxed(line: &UIColor, width: CGFloat, round: CGFloat, outer: &UIView) -> Retained<UIView> {
    let mtm = outer.mtm();
    let inner = UIView::new(mtm);
    outer.setBackgroundColor(Some(line));
    outer.layer().setCornerRadius(round);
    inner.setBackgroundColor(Some(&theme::surface()));
    inner.layer().setCornerRadius(round - width);
    inner.setClipsToBounds(true);
    fill(outer, &inner, width, width);
    inner
}

pub fn label(
    text: &str,
    font: &UIFont,
    color: &UIColor,
    mtm: MainThreadMarker,
) -> Retained<UILabel> {
    let l = UILabel::new(mtm);
    l.setText(Some(&ns(text)));
    l.setNumberOfLines(0);
    l.setAdjustsFontForContentSizeCategory(true);
    // SAFETY: a label may have a font and a color
    unsafe {
        l.setFont(Some(font));
        l.setTextColor(Some(color));
    }
    l
}

fn symbol(
    name: &str,
    size: CGFloat,
    color: &UIColor,
    mtm: MainThreadMarker,
) -> Retained<UIImageView> {
    let v = UIImageView::new(mtm);
    v.setImage(UIImage::systemImageNamed(&ns(name)).as_deref());
    v.setPreferredSymbolConfiguration(Some(
        &UIImageSymbolConfiguration::configurationWithPointSize_weight(
            size,
            UIImageSymbolWeight::Regular,
        ),
    ));
    // SAFETY: any view may have a tint
    unsafe { v.setTintColor(Some(color)) };
    v.setContentMode(UIViewContentMode::Center);
    v
}

fn traits(v: &UIView, of: UIAccessibilityTraits) {
    v.setAccessibilityTraits(of, v.mtm());
}

/// UIKit's own numbers for what a view is, read out by VoiceOver.
fn is_button() -> UIAccessibilityTraits {
    // SAFETY: a constant of UIKit's
    unsafe { UIAccessibilityTraitButton }
}

/// Do `act` when `c` is tapped.
fn on_tap(c: &UIControl, act: &Act, page: &PageView) {
    let (act, page) = (act.clone(), Weak::new(page));
    c.addAction_forControlEvents(
        &doing(c.mtm(), move || {
            if let Some(p) = page.load() {
                p.act(&act);
            }
        }),
        UIControlEvents::TouchUpInside,
    );
}

pub fn doing(mtm: MainThreadMarker, what: impl Fn() + 'static) -> Retained<UIAction> {
    let block = RcBlock::new(move |_: NonNull<UIAction>| what());
    // SAFETY: a valid block, which the action copies
    unsafe { UIAction::actionWithHandler(RcBlock::as_ptr(&block), mtm) }
}

/// A view that's one button, whatever is in it: `inside` doesn't take taps, and VoiceOver reads `name`.
pub fn tappable(
    inside: &UIView,
    across: CGFloat,
    down: CGFloat,
    name: &str,
    act: &Act,
    page: &PageView,
) -> Retained<UIControl> {
    let c = one_button(inside, across, down, name);
    on_tap(&c, act, page);
    c
}

/// The same, before it does anything.
pub fn one_button(
    inside: &UIView,
    across: CGFloat,
    down: CGFloat,
    name: &str,
) -> Retained<UIControl> {
    let mtm = inside.mtm();
    let c = UIControl::new(mtm);
    inside.setUserInteractionEnabled(false);
    fill(&c, inside, across, down);
    c.setIsAccessibilityElement(true, mtm);
    c.setAccessibilityLabel(Some(&ns(name)), mtm);
    traits(&c, is_button());
    c
}

/// A button with words on it.
pub fn button(
    text: &str,
    ground: Option<&UIColor>,
    ink: &UIColor,
    mtm: MainThreadMarker,
    what: impl Fn() + 'static,
) -> Retained<UIButton> {
    let c = if ground.is_some() {
        UIButtonConfiguration::filledButtonConfiguration(mtm)
    } else {
        UIButtonConfiguration::plainButtonConfiguration(mtm)
    };
    c.setTitle(Some(&ns(text)));
    c.setBaseBackgroundColor(ground);
    c.setBaseForegroundColor(Some(ink));
    c.setCornerStyle(UIButtonConfigurationCornerStyle::Capsule);
    c.setContentInsets(NSDirectionalEdgeInsets {
        top: 8.0,
        leading: 16.0,
        bottom: 8.0,
        trailing: 16.0,
    });
    let b = UIButton::buttonWithConfiguration_primaryAction(&c, Some(&doing(mtm, what)));
    if let Some(l) = b.titleLabel() {
        l.setTextAlignment(NSTextAlignment::Center);
    }
    b.heightAnchor()
        .constraintGreaterThanOrEqualToConstant(TOUCH)
        .setActive(true);
    b
}

fn act_button(b: &Button, page: &PageView) -> Retained<UIButton> {
    let (act, to) = (b.act.clone(), Weak::new(page));
    let what = move || {
        if let Some(p) = to.load() {
            p.act(&act);
        }
    };
    if b.main {
        button(
            &b.label,
            Some(&theme::main()),
            &theme::white(),
            page.mtm(),
            what,
        )
    } else {
        button(
            &b.label,
            Some(&theme::chip()),
            &theme::ink(),
            page.mtm(),
            what,
        )
    }
}

/// A button that's only a picture; VoiceOver reads its name.
pub fn icon_button(icon: &str, name: &str, mtm: MainThreadMarker) -> Retained<UIButton> {
    let c = UIButtonConfiguration::plainButtonConfiguration(mtm);
    c.setImage(UIImage::systemImageNamed(&ns(icon)).as_deref());
    // (it grows with the letters only as far as its button has room)
    let size = UIFontMetrics::defaultMetrics().scaledValueForValue(17.0);
    c.setPreferredSymbolConfigurationForImage(Some(
        &UIImageSymbolConfiguration::configurationWithPointSize(size.min(26.0)),
    ));
    c.setBaseForegroundColor(Some(&theme::ink()));
    c.setContentInsets(NSDirectionalEdgeInsets {
        top: 0.0,
        leading: 0.0,
        bottom: 0.0,
        trailing: 0.0,
    });
    let b = UIButton::buttonWithConfiguration_primaryAction(&c, None);
    b.setAccessibilityLabel(Some(&ns(name)), mtm);
    sized(&b, Some(TOUCH), Some(TOUCH));
    give(&b, 1000.0);
    b
}

/// What opens under a button when it's tapped.
pub fn menu(items: &[Retained<UIAction>], mtm: MainThreadMarker) -> Retained<UIMenu> {
    let all: Vec<Retained<UIMenuElement>> = items
        .iter()
        .map(|a| Retained::into_super(a.clone()))
        .collect();
    UIMenu::menuWithChildren(&NSArray::from_retained_slice(&all), mtm)
}

/// Three dots with what else can be done.
fn dots(all: &[Button], of: &str, page: &PageView) -> Retained<UIButton> {
    let mtm = page.mtm();
    let items: Vec<Retained<UIAction>> = all
        .iter()
        .map(|b| {
            let (act, to) = (b.act.clone(), Weak::new(page));
            let a = doing(mtm, move || {
                if let Some(p) = to.load() {
                    p.act(&act);
                }
            });
            a.setTitle(&ns(&b.label));
            a
        })
        .collect();
    let b = icon_button("ellipsis", &format!("More for {of}"), mtm);
    if let Some(c) = b.configuration() {
        c.setBaseForegroundColor(Some(&theme::quiet()));
        b.setConfiguration(Some(&c));
    }
    b.setMenu(Some(&menu(&items, mtm)));
    b.setShowsMenuAsPrimaryAction(true);
    b
}

/// The letters are at one of the sizes for people who need them large.
fn large(page: &PageView) -> bool {
    // SAFETY: read on the main thread
    let size = unsafe { page.traitCollection().preferredContentSizeCategory() };
    size.to_string().contains("Accessibility")
}

/// Buttons side by side, in a line that scrolls when they don't fit; one under another when the letters are large.
fn buttons(all: &[Button], page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let views: Vec<Retained<UIView>> = all
        .iter()
        .map(|b| Retained::into_super(Retained::into_super(act_button(b, page))))
        .collect();
    if !large(page) {
        return strip(&views, 8.0, mtm);
    }
    let s = stack(true, 8.0, mtm);
    for v in &views {
        s.addArrangedSubview(v);
    }
    Retained::into_super(s)
}

/// Things in a line that scrolls when they don't fit.
fn strip(all: &[Retained<UIView>], gap: CGFloat, mtm: MainThreadMarker) -> Retained<UIView> {
    let scroll = UIScrollView::new(mtm);
    scroll.setShowsHorizontalScrollIndicator(false);
    // (what doesn't fit goes on to the screen's edge, so it's seen that there's more)
    scroll.setClipsToBounds(false);
    let s = stack(false, gap, mtm);
    s.setAlignment(UIStackViewAlignment::Top);
    for v in all {
        give(v, 1000.0);
        s.addArrangedSubview(v);
    }
    fill(&scroll, &s, 0.0, 0.0);
    s.heightAnchor()
        .constraintEqualToAnchor(&scroll.heightAnchor())
        .setActive(true);
    Retained::into_super(scroll)
}

/// Words in one font and color, to put beside others in one text.
fn piece(text: &str, font: &UIFont, ink: &UIColor) -> Retained<NSMutableAttributedString> {
    let t =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &ns(text));
    let all = NSRange::new(0, t.length());
    // SAFETY: constants of UIKit's, each with a value of its own kind, over the whole piece
    unsafe {
        t.addAttribute_value_range(NSFontAttributeName, font, all);
        t.addAttribute_value_range(NSForegroundColorAttributeName, ink, all);
    }
    t
}

fn words(spans: &[Span], size: CGFloat, page: &PageView) -> Retained<UILabel> {
    let mtm = page.mtm();
    let l = label("", &theme::font(size, theme::REGULAR), &theme::ink(), mtm);
    let text = NSMutableAttributedString::new();
    for s in spans {
        let shown = if s.source > 0 {
            // (thin spaces, so the number stands in a small box of its own)
            format!("\u{2009}{}\u{2009}", s.text)
        } else {
            s.text.clone()
        };
        let piece = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &ns(&shown),
        );
        let all = NSRange::new(0, piece.length());
        let heavy = s.bold || s.source > 0;
        let font = theme::font(
            if s.source > 0 { size - 4.0 } else { size },
            if heavy {
                theme::SEMIBOLD
            } else {
                theme::REGULAR
            },
        );
        let ink = if s.source > 0 {
            theme::source_ink()
        } else {
            theme::ink()
        };
        // SAFETY: constants of UIKit's, each with a value of its own kind, over the whole piece
        unsafe {
            piece.addAttribute_value_range(NSFontAttributeName, &font, all);
            piece.addAttribute_value_range(NSForegroundColorAttributeName, &ink, all);
            if s.hit || s.source > 0 {
                let ground = if s.hit { theme::hit() } else { theme::source() };
                piece.addAttribute_value_range(NSBackgroundColorAttributeName, &ground, all);
            }
        }
        text.appendAttributedString(&piece);
    }
    l.setAttributedText(Some(&text));
    l
}

/// A picture in a frame, filled once it comes.
fn picture(
    path: &str,
    w: Option<CGFloat>,
    h: CGFloat,
    round: CGFloat,
    page: &PageView,
) -> Retained<UIImageView> {
    let v = UIImageView::new(page.mtm());
    v.setBackgroundColor(Some(&theme::chip()));
    v.setContentMode(UIViewContentMode::ScaleAspectFill);
    v.setClipsToBounds(true);
    v.layer().setCornerRadius(round);
    sized(&v, w, Some(h));
    media::show(path, &v);
    v
}

fn lead(l: &Lead, page: &PageView) -> Option<Retained<UIView>> {
    let mtm = page.mtm();
    let tile = |inside: &UIView, ground: &UIColor, round: CGFloat| {
        let v = UIView::new(mtm);
        v.setBackgroundColor(Some(ground));
        v.layer().setCornerRadius(round);
        sized(&v, Some(TOUCH), Some(TOUCH));
        fill(&v, inside, 0.0, 0.0);
        v
    };
    Some(match l {
        Lead::None => return None,
        Lead::Play => tile(
            &symbol("play.fill", 17.0, &theme::white(), mtm),
            &theme::main(),
            TOUCH / 2.0,
        ),
        Lead::Icon(name) => tile(
            &symbol(name, 19.0, &theme::ink(), mtm),
            &theme::chip(),
            12.0,
        ),
        Lead::Picture(path) => Retained::into_super(picture(path, Some(TOUCH), TOUCH, 12.0, page)),
        Lead::Face(path) => {
            Retained::into_super(picture(path, Some(TOUCH), TOUCH, TOUCH / 2.0, page))
        }
        Lead::Letter(letter) => {
            let l = label(
                letter,
                &UIFont::systemFontOfSize_weight(18.0, theme::SEMIBOLD),
                &theme::source_ink(),
                mtm,
            );
            l.setTextAlignment(NSTextAlignment::Center);
            tile(&l, &theme::source(), TOUCH / 2.0)
        }
    })
}

/// VoiceOver says of a file's buttons that they're chosen, or stops saying so.
fn say_chosen(v: &UIView, on: bool) {
    // SAFETY: a constant of UIKit's
    let chosen = unsafe { UIAccessibilityTraitSelected };
    for b in v.subviews().iter() {
        let has = b.accessibilityTraits(b.mtm());
        if b.isAccessibilityElement(b.mtm()) && has & is_button() != 0 {
            traits(&b, if on { has | chosen } else { has & !chosen });
        }
        say_chosen(&b, on);
    }
}

/// A file is among those chosen, or isn't any more: a check mark at its corner.
pub fn mark(v: &UIView, on: bool) {
    /// The check mark, among what's in the view.
    const CHECK: isize = 7301;
    if let Some(c) = v.viewWithTag(CHECK) {
        c.removeFromSuperview();
    }
    say_chosen(v, on);
    if !on {
        v.setBackgroundColor(None);
        return;
    }
    v.layer().setCornerRadius(10.0);
    v.setBackgroundColor(Some(&theme::source()));
    let c = symbol("checkmark.circle.fill", 24.0, &theme::accent(), v.mtm());
    c.setTag(CHECK);
    c.setBackgroundColor(Some(&theme::surface()));
    c.layer().setCornerRadius(14.0);
    sized(&c, Some(28.0), Some(28.0));
    v.addSubview(&c);
    NSLayoutConstraint::activateConstraints(
        &NSArray::from_retained_slice(&[
            c.topAnchor()
                .constraintEqualToAnchor_constant(&v.topAnchor(), 6.0),
            c.trailingAnchor()
                .constraintEqualToAnchor_constant(&v.trailingAnchor(), -6.0),
        ]),
        v.mtm(),
    );
}

fn row(r: &Row, page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let body = stack(true, 3.0, mtm);
    if !r.title.is_empty() {
        body.addArrangedSubview(&label(
            &r.title,
            &theme::font(17.0, theme::SEMIBOLD),
            &theme::ink(),
            mtm,
        ));
    }
    if !r.detail.is_empty() {
        body.addArrangedSubview(&label(
            &r.detail,
            &theme::font(14.0, theme::REGULAR),
            &theme::quiet(),
            mtm,
        ));
    }
    if !r.text.is_empty() {
        body.addArrangedSubview(&words(&r.text, 16.0, page));
    }
    if !r.tags.is_empty() {
        let line = stack(false, 6.0, mtm);
        for t in &r.tags {
            let v = UIView::new(mtm);
            let inner = boxed(&theme::line(), 1.0, 8.0, &v);
            let l = label(t, &theme::font(13.0, theme::REGULAR), &theme::quiet(), mtm);
            l.setNumberOfLines(1);
            fill(&inner, &l, 7.0, 3.0);
            line.addArrangedSubview(&v);
        }
        line.addArrangedSubview(&UIView::new(mtm));
        body.addArrangedSubview(&line);
    }
    if let Some(done) = r.done {
        let p = UIProgressView::new(mtm);
        p.setProgress(done as f32);
        p.setProgressTintColor(Some(&theme::accent()));
        p.setTrackTintColor(Some(&theme::chip()));
        p.setAccessibilityLabel(Some(&ns(&r.title)), mtm);
        body.addArrangedSubview(&p);
    }
    let line = stack(false, 12.0, mtm);
    line.setAlignment(UIStackViewAlignment::Top);
    if let Some(v) = lead(&r.lead, page) {
        match &r.lead_act {
            Some(a) => {
                let name = match a {
                    Act::Do { said, .. } => format!("{said}: {}", r.title),
                    _ => format!("Play {}", r.title),
                };
                line.addArrangedSubview(&tappable(&v, 0.0, 0.0, &name, a, page));
            }
            None => line.addArrangedSubview(&v),
        }
    }
    let read = [&r.title, &r.detail]
        .into_iter()
        .cloned()
        .chain(std::iter::once(
            r.text.iter().map(|s| s.text.as_str()).collect::<String>(),
        ))
        .chain(r.tags.iter().cloned())
        .chain(r.state.iter().map(|s| s.label.clone()))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    match &r.act {
        Some(a) => line.addArrangedSubview(&tappable(&body, 0.0, 0.0, &read, a, page)),
        None => line.addArrangedSubview(&body),
    }
    if let Some(s) = &r.state {
        let ink = if s.good {
            theme::good()
        } else {
            theme::quiet()
        };
        let l = label(&s.label, &theme::font(14.0, theme::SEMIBOLD), &ink, mtm);
        // (the words beside it give way, not this)
        give(&l, 1000.0);
        line.addArrangedSubview(&l);
    }
    if !r.menu.is_empty() {
        let of = if r.title.is_empty() {
            &r.detail
        } else {
            &r.title
        };
        line.addArrangedSubview(&dots(&r.menu, of, page));
    }
    let all = stack(true, 10.0, mtm);
    all.addArrangedSubview(&line);
    if !r.buttons.is_empty() {
        all.addArrangedSubview(&buttons(&r.buttons, page));
    }
    let v = UIView::new(mtm);
    fill(&v, &all, 0.0, 8.0);
    v.heightAnchor()
        .constraintGreaterThanOrEqualToConstant(TOUCH)
        .setActive(true);
    if let Some(at) = r.said_at {
        page.said(at, &v);
    }
    if let Some(Act::Open(Go::Item { id, .. })) = &r.act {
        page.file(id, &v);
    }
    v
}

fn chips(all: &[Chip], page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let views: Vec<Retained<UIView>> = all
        .iter()
        .map(|c| {
            let text = match c.count {
                Some(n) => format!("{}  {n}", c.label),
                None => c.label.clone(),
            };
            let (act, to) = (c.act.clone(), Weak::new(page));
            let (ground, ink) = if c.on {
                (theme::ink(), theme::page())
            } else {
                (theme::chip(), theme::ink())
            };
            let b = button(&text, Some(&ground), &ink, mtm, move || {
                if let Some(p) = to.load() {
                    p.act(&act);
                }
            });
            if c.on {
                // SAFETY: a constant of UIKit's
                traits(&b, is_button() | unsafe { UIAccessibilityTraitSelected });
            }
            Retained::into_super(Retained::into_super(b))
        })
        .collect();
    let v = strip(&views, 8.0, mtm);
    if let Some(on) = all.iter().position(|c| c.on) {
        show(&v, &views[on]);
    }
    v
}

/// Scroll `line` to `one` of the things in it, once they have their places.
fn show(line: &UIView, one: &UIView) {
    let both = MainThreadBound::new((Weak::new(line), Weak::new(one)), line.mtm());
    to_main(move |mtm| {
        let (line, one) = both.into_inner(mtm);
        if let (Some(line), Some(one)) = (line.load(), one.load())
            && let Some(line) = line.downcast_ref::<UIScrollView>()
        {
            line.layoutIfNeeded();
            // (one wider than the strip, in very large text, shows its start)
            let mut place = one.frame();
            place.size.width = place
                .size
                .width
                .min(line.bounds().size.width - 2.0 * place.origin.x.min(16.0));
            line.scrollRectToVisible_animated(place, false);
        }
    });
}

fn tabs(all: &[Chip], page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let views: Vec<Retained<UIView>> = all
        .iter()
        .map(|c| {
            let text = match c.count {
                Some(n) => format!("{} {n}", c.label),
                None => c.label.clone(),
            };
            let (weight, ink) = if c.on {
                (theme::SEMIBOLD, theme::ink())
            } else {
                (theme::REGULAR, theme::quiet())
            };
            let s = stack(true, 6.0, mtm);
            let l = label(&text, &theme::font(16.0, weight), &ink, mtm);
            l.setNumberOfLines(1);
            s.addArrangedSubview(&l);
            let under = UIView::new(mtm);
            if c.on {
                under.setBackgroundColor(Some(&theme::accent()));
            }
            sized(&under, None, Some(3.0));
            s.addArrangedSubview(&under);
            let t = tappable(&s, 0.0, 9.0, &text, &c.act, page);
            if c.on {
                // SAFETY: a constant of UIKit's
                traits(&t, is_button() | unsafe { UIAccessibilityTraitSelected });
            }
            Retained::into_super(t)
        })
        .collect();
    strip(&views, 22.0, mtm)
}

fn head(
    title: &str,
    detail: &str,
    link: Option<&(String, Act)>,
    page: &PageView,
) -> Retained<UIView> {
    let mtm = page.mtm();
    let s = stack(false, 8.0, mtm);
    s.setAlignment(UIStackViewAlignment::FirstBaseline);
    // (one text, so a long title and its detail wrap as words do)
    let t = label("", &theme::font(20.0, theme::HEAVY), &theme::ink(), mtm);
    let text = NSMutableAttributedString::new();
    text.appendAttributedString(&piece(
        title,
        &theme::font(20.0, theme::HEAVY),
        &theme::ink(),
    ));
    if !detail.is_empty() {
        text.appendAttributedString(&piece(
            &format!("  {detail}"),
            &theme::font(14.0, theme::REGULAR),
            &theme::quiet(),
        ));
    }
    t.setAttributedText(Some(&text));
    // SAFETY: a constant of UIKit's
    traits(&t, unsafe { UIAccessibilityTraitHeader });
    give(&t, 200.0);
    s.addArrangedSubview(&t);
    if let Some((text, act)) = link {
        let l = label(
            text,
            &theme::font(15.0, theme::SEMIBOLD),
            &theme::accent(),
            mtm,
        );
        give(&l, 900.0);
        let l = tappable(&l, 0.0, 8.0, text, act, page);
        give(&l, 900.0);
        s.addArrangedSubview(&l);
    }
    let v = UIView::new(mtm);
    fill(&v, &s, 0.0, 6.0);
    v
}

fn tiles(all: &[Tile], page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let rows = stack(true, 10.0, mtm);
    // (one across when the letters are large, so no word is broken)
    for two in all.chunks(if large(page) { 1 } else { 2 }) {
        let line = stack(false, 10.0, mtm);
        line.setDistribution(UIStackViewDistribution::FillEqually);
        for t in two {
            let (ground, ink, quiet) = if t.main {
                (theme::main(), theme::white(), theme::white())
            } else {
                (theme::surface(), theme::ink(), theme::quiet())
            };
            let s = stack(true, 4.0, mtm);
            s.setAlignment(UIStackViewAlignment::Leading);
            let i = symbol(t.icon, 24.0, &ink, mtm);
            sized(&i, None, Some(34.0));
            s.addArrangedSubview(&i);
            s.addArrangedSubview(&label(
                &t.title,
                &theme::font(17.0, theme::SEMIBOLD),
                &ink,
                mtm,
            ));
            s.addArrangedSubview(&label(
                &t.detail,
                &theme::font(14.0, theme::REGULAR),
                &quiet,
                mtm,
            ));
            let c = tappable(
                &s,
                16.0,
                14.0,
                &format!("{}, {}", t.title, t.detail),
                &t.act,
                page,
            );
            c.setBackgroundColor(Some(&ground));
            c.layer().setCornerRadius(18.0);
            line.addArrangedSubview(&c);
        }
        rows.addArrangedSubview(&line);
    }
    Retained::into_super(rows)
}

/// A picture with its words under it, `w` wide (None: as wide as there's room).
fn framed(p: &Picture, w: Option<CGFloat>, h: CGFloat, page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let s = stack(true, 4.0, mtm);
    let v = picture(&p.path, w, h, 12.0, page);
    let name = if p.label.is_empty() {
        "Picture"
    } else {
        &p.label
    };
    match &p.act {
        Some(a) => s.addArrangedSubview(&tappable(&v, 0.0, 0.0, name, a, page)),
        None => {
            v.setIsAccessibilityElement(true, mtm);
            v.setAccessibilityLabel(Some(&ns(name)), mtm);
            s.addArrangedSubview(&v);
        }
    }
    for (text, ink) in [(&p.label, theme::ink()), (&p.detail, theme::quiet())] {
        if !text.is_empty() {
            let l = label(text, &theme::font(13.0, theme::REGULAR), &ink, mtm);
            l.setNumberOfLines(2);
            s.addArrangedSubview(&l);
        }
    }
    if let Some(b) = &p.button {
        s.addArrangedSubview(&act_button(b, page));
    }
    if let Some(Act::Open(Go::Item { id, .. })) = &p.act {
        page.file(id, &s);
    }
    Retained::into_super(s)
}

/// A few side by side, more in lines of three.
fn pictures(all: &[Picture], page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    if let [one] = all {
        return framed(one, None, 260.0, page);
    }
    if all.len() <= 6 {
        let views: Vec<_> = all
            .iter()
            .map(|p| framed(p, Some(148.0), 112.0, page))
            .collect();
        return strip(&views, 10.0, mtm);
    }
    let rows = stack(true, 10.0, mtm);
    for three in all.chunks(3) {
        let line = stack(false, 8.0, mtm);
        line.setDistribution(UIStackViewDistribution::FillEqually);
        line.setAlignment(UIStackViewAlignment::Top);
        for i in 0..3 {
            match three.get(i) {
                Some(p) => line.addArrangedSubview(&framed(p, None, 104.0, page)),
                None => line.addArrangedSubview(&UIView::new(mtm)),
            }
        }
        rows.addArrangedSubview(&line);
    }
    Retained::into_super(rows)
}

fn faces(all: &[(String, Act)], page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let views: Vec<Retained<UIView>> = all
        .iter()
        .map(|(name, act)| {
            let s = stack(true, 4.0, mtm);
            s.setAlignment(UIStackViewAlignment::Center);
            let first = name.chars().next().map(|c| c.to_uppercase().collect());
            if let Some(v) = lead(&Lead::Letter(first.unwrap_or_default()), page) {
                s.addArrangedSubview(&v);
            }
            let l = label(name, &theme::font(13.0, theme::REGULAR), &theme::ink(), mtm);
            l.setNumberOfLines(2);
            l.setTextAlignment(NSTextAlignment::Center);
            s.addArrangedSubview(&l);
            let c = tappable(&s, 0.0, 0.0, name, act, page);
            sized(&c, Some(76.0), None);
            Retained::into_super(c)
        })
        .collect();
    strip(&views, 8.0, mtm)
}

/// What an empty box says, in letters anyone can read (iOS's own grey is too light on white).
pub fn hint_in(f: &UITextField, hint: &str) {
    let t =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &ns(hint));
    let all = NSRange::new(0, t.length());
    // SAFETY: a constant of UIKit's with a color, over the whole text
    unsafe { t.addAttribute_value_range(NSForegroundColorAttributeName, &theme::quiet(), all) };
    f.setAttributedPlaceholder(Some(&t));
}

/// The box to search or ask in. `large`: Home's own, with a button to add something and one to go.
fn field(text: &str, hint: &str, of: Field, large: bool, page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let f = UITextField::new(mtm);
    f.setText(Some(&ns(text)));
    hint_in(&f, hint);
    f.setBorderStyle(UITextBorderStyle::None);
    f.setFont(Some(&theme::font(17.0, theme::REGULAR)));
    f.setTextColor(Some(&theme::ink()));
    f.setAdjustsFontForContentSizeCategory(true);
    f.setClearButtonMode(UITextFieldViewMode::Always);
    set_text_trait(&f, sel!(setReturnKeyType:), UIReturnKeyType::Search.0);
    let small = UITextAutocapitalizationType::None.0;
    set_text_trait(&f, sel!(setAutocapitalizationType:), small);
    f.setAccessibilityLabel(Some(&ns(hint)), mtm);
    let typed = |to: Weak<PageView>, f: Weak<UITextField>, done: bool| {
        move || {
            if let (Some(p), Some(f)) = (to.load(), f.load()) {
                let words = f.text().map(|t| t.to_string()).unwrap_or_default();
                p.typed(of, words.trim(), done);
            }
        }
    };
    let go = typed(Weak::new(page), Weak::new(&f), true);
    f.addAction_forControlEvents(&doing(mtm, go), UIControlEvents::EditingDidEndOnExit);
    if of == Field::Search {
        let near = typed(Weak::new(page), Weak::new(&f), false);
        f.addAction_forControlEvents(&doing(mtm, near), UIControlEvents::EditingChanged);
    }
    let line = stack(false, 8.0, mtm);
    line.setAlignment(UIStackViewAlignment::Center);
    let small = |icon: &str, name: &str, ground: &UIColor, ink: &UIColor| {
        let s = symbol(icon, 17.0, ink, mtm);
        let v = UIView::new(mtm);
        v.setBackgroundColor(Some(ground));
        v.layer().setCornerRadius(TOUCH / 2.0);
        v.setUserInteractionEnabled(false);
        fill(&v, &s, 0.0, 0.0);
        let c = UIControl::new(mtm);
        fill(&c, &v, 0.0, 0.0);
        sized(&c, Some(TOUCH), Some(TOUCH));
        c.setIsAccessibilityElement(true, mtm);
        c.setAccessibilityLabel(Some(&ns(name)), mtm);
        traits(&c, is_button());
        c
    };
    if large {
        let add = small("plus", "Add something", &theme::surface(), &theme::ink());
        on_tap(&add, &Act::Open(fusion_phone::page::Go::Capture), page);
        line.addArrangedSubview(&add);
    } else {
        let glass = symbol("magnifyingglass", 16.0, &theme::quiet(), mtm);
        sized(&glass, Some(24.0), Some(TOUCH));
        line.addArrangedSubview(&glass);
    }
    line.addArrangedSubview(&f);
    if large {
        let go = small("arrow.right", "Search", &theme::main(), &theme::white());
        let act = typed(Weak::new(page), Weak::new(&f), true);
        go.addAction_forControlEvents(&doing(mtm, act), UIControlEvents::TouchUpInside);
        line.addArrangedSubview(&go);
    }
    let v = UIView::new(mtm);
    let tall = if large { 60.0 } else { 48.0 };
    let inner = boxed(&theme::edge(), 1.5, tall / 2.0, &v);
    fill(&inner, &line, if large { 6.5 } else { 12.0 }, 0.0);
    v.heightAnchor()
        .constraintGreaterThanOrEqualToConstant(tall)
        .setActive(true);
    page.field_is(&f);
    if of == Field::Search {
        // what's typed may go on like this
        let s = stack(true, 8.0, mtm);
        s.addArrangedSubview(&v);
        let under = stack(true, 0.0, mtm);
        s.addArrangedSubview(&under);
        page.suggestions_go_in(&under);
        return Retained::into_super(s);
    }
    v
}

fn brand(mtm: MainThreadMarker) -> Retained<UIView> {
    let s = stack(true, 10.0, mtm);
    s.setAlignment(UIStackViewAlignment::Center);
    let mark = UIImageView::new(mtm);
    mark.setImage(UIImage::imageNamed(&ns("Mark")).as_deref());
    mark.setContentMode(UIViewContentMode::ScaleAspectFit);
    sized(&mark, Some(96.0), Some(72.0));
    s.addArrangedSubview(&mark);
    let name = label(
        "Fusion",
        &theme::font(38.0, theme::HEAVY),
        &theme::ink(),
        mtm,
    );
    // SAFETY: a constant of UIKit's
    traits(&name, unsafe { UIAccessibilityTraitHeader });
    s.addArrangedSubview(&name);
    // (an iPad has the room: the search sits where the eyes are, not under the bar)
    if UIDevice::currentDevice(mtm).userInterfaceIdiom() == UIUserInterfaceIdiom::Pad {
        s.setLayoutMarginsRelativeArrangement(true);
        s.setDirectionalLayoutMargins(NSDirectionalEdgeInsets {
            top: 120.0,
            leading: 0.0,
            bottom: 0.0,
            trailing: 0.0,
        });
    }
    let v = UIView::new(mtm);
    fill(&v, &s, 0.0, 28.0);
    v
}

/// The view of a block. None: one the page itself takes care of (what's asked for later).
pub fn view(b: &Block, page: &PageView) -> Option<Retained<UIView>> {
    let mtm = page.mtm();
    Some(match b {
        Block::Later { .. } | Block::More(_) => return None,
        Block::Brand => brand(mtm),
        Block::Ask => field("", "Search or ask anything", Field::Search, true, page),
        Block::Field { words, hint, of } => field(words, hint, *of, false, page),
        Block::Sections(c) | Block::Try(c) => chips(c, page),
        Block::Tabs(c) => tabs(c, page),
        Block::Head {
            title,
            detail,
            link,
        } => head(title, detail, link.as_ref(), page),
        Block::Row(r) => row(r, page),
        Block::Tiles(t) => tiles(t, page),
        Block::Pictures(p) => pictures(p, page),
        Block::Faces(f) => faces(f, page),
        Block::Note(t) => {
            let l = label(t, &theme::font(15.0, theme::REGULAR), &theme::quiet(), mtm);
            // SAFETY: a constant of UIKit's
            traits(&l, unsafe { UIAccessibilityTraitStaticText });
            Retained::into_super(l)
        }
        Block::Pal(p) => game::pal(p, page),
        Block::Swipe(c) => game::swipe(c, page),
        Block::Odd(o) => game::odd(o, page),
        Block::Keys(all) => game::keys(all, page),
        Block::Link { label: text, act } => {
            let l = label(
                text,
                &theme::font(16.0, theme::SEMIBOLD),
                &theme::accent(),
                mtm,
            );
            l.setTextAlignment(NSTextAlignment::Center);
            Retained::into_super(tappable(&l, 0.0, 12.0, text, act, page))
        }
        Block::Card {
            title,
            link,
            text,
            pictures: shown,
            buttons: all,
            note,
        } => {
            let s = stack(true, 12.0, mtm);
            if !title.is_empty() {
                s.addArrangedSubview(&head(title, "", link.as_ref(), page));
            }
            if !text.is_empty() {
                s.addArrangedSubview(&words(text, 17.0, page));
            }
            if !shown.is_empty() {
                let views: Vec<_> = shown
                    .iter()
                    .map(|p| framed(p, Some(148.0), 148.0, page))
                    .collect();
                s.addArrangedSubview(&strip(&views, 12.0, mtm));
            }
            if !note.is_empty() {
                s.addArrangedSubview(&label(
                    note,
                    &theme::font(13.0, theme::REGULAR),
                    &theme::quiet(),
                    mtm,
                ));
            }
            if !all.is_empty() {
                s.addArrangedSubview(&buttons(all, page));
            }
            let v = UIView::new(mtm);
            let inner = boxed(&theme::line(), 1.0, 18.0, &v);
            fill(&inner, &s, 16.0, 14.0);
            v
        }
    })
}
