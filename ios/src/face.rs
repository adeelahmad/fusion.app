//! How the keyboard looks: a key's face, the letter that pops up over a finger, Fusion's mark, and the panel that
//! stands in place of the keys. What they show and do is in `keys.rs`.

use block2::RcBlock;
use fusion_phone::keyboard::{Panel, Tile};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, Message};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGLineCap, CGLineJoin};
use objc2_foundation::NSInteger;
use objc2_ui_kit::{
    NSLineBreakMode, NSObjectUIAccessibility, NSTextAlignment, UIAccessibilityTraitHeader,
    UIActivityIndicatorView, UIBezierPath, UIButton, UIColor, UIControlEvents, UIFont,
    UIGraphicsImageRenderer, UIGraphicsImageRendererContext, UIImage, UIImageSymbolConfiguration,
    UIImageSymbolWeight, UIImageView, UILabel, UIScrollView, UIScrollViewDelegate, UIView,
    UIViewContentMode,
};

use crate::platform::ns;
use crate::theme;

pub fn rect(x: CGFloat, y: CGFloat, w: CGFloat, h: CGFloat) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w.max(0.0), h.max(0.0)))
}

const ROUND: CGFloat = 7.0;

/// The keyboard's grounds. Solid, so that a key's shadow doesn't show through it.
#[derive(Clone, Copy, PartialEq)]
pub enum Ground {
    Letter,
    /// Shift, Delete and the others.
    Side,
    /// Return where it sends or searches.
    Go,
}

impl Ground {
    pub fn color(self, dark: bool) -> Retained<UIColor> {
        let gray = |r: f64, g: f64, b: f64| {
            UIColor::colorWithRed_green_blue_alpha(r / 255.0, g / 255.0, b / 255.0, 1.0)
        };
        match (self, dark) {
            (Ground::Letter, true) => gray(107.0, 107.0, 110.0),
            (Ground::Letter, false) => UIColor::whiteColor(),
            (Ground::Side, true) => gray(70.0, 70.0, 73.0),
            (Ground::Side, false) => gray(172.0, 178.0, 189.0),
            (Ground::Go, _) => theme::main(),
        }
    }

    pub fn ink(self, dark: bool) -> Retained<UIColor> {
        if dark || self == Ground::Go {
            UIColor::whiteColor()
        } else {
            UIColor::blackColor()
        }
    }

    /// While a finger is on it.
    pub fn pressed(self) -> Ground {
        match self {
            Ground::Letter => Ground::Side,
            _ => Ground::Letter,
        }
    }
}

pub fn symbol(name: &str, size: CGFloat) -> Option<Retained<UIImage>> {
    let how = UIImageSymbolConfiguration::configurationWithPointSize_weight(
        size,
        UIImageSymbolWeight::Regular,
    );
    UIImage::systemImageNamed(&ns(name)).and_then(|i| i.imageByApplyingSymbolConfiguration(&how))
}

/// A key: the button takes the touch, gaps around it included, and the face is what's seen.
pub struct KeyFace {
    pub button: Retained<UIButton>,
    face: Retained<UIView>,
    label: Retained<UILabel>,
    image: Retained<UIImageView>,
}

impl KeyFace {
    pub fn new(button: Retained<UIButton>) -> KeyFace {
        let mtm = button.mtm();
        let face = UIView::new(mtm);
        face.setUserInteractionEnabled(false);
        let layer = face.layer();
        layer.setCornerRadius(ROUND);
        layer.setShadowOffset(CGSize::new(0.0, 1.0));
        layer.setShadowRadius(0.0);
        let label = UILabel::new(mtm);
        label.setTextAlignment(NSTextAlignment::Center);
        label.setAdjustsFontSizeToFitWidth(true);
        label.setMinimumScaleFactor(0.6);
        let image = UIImageView::new(mtm);
        image.setContentMode(UIViewContentMode::Center);
        face.addSubview(&label);
        face.addSubview(&image);
        button.addSubview(&face);
        KeyFace {
            button,
            face,
            label,
            image,
        }
    }

    pub fn paint(&self, ground: Ground, dark: bool) {
        self.face.setBackgroundColor(Some(&ground.color(dark)));
        self.face
            .layer()
            .setShadowOpacity(if dark { 0.45 } else { 0.3 });
        let ink = ground.ink(dark);
        // SAFETY: both may have any color
        unsafe {
            self.label.setTextColor(Some(&ink));
            self.image.setTintColor(Some(&ink));
        }
    }

    /// Letters or a symbol of the system's on it.
    pub fn show(&self, text: &str, icon: &str, size: CGFloat) {
        // SAFETY: a label may have any font
        unsafe {
            self.label.setFont(Some(&UIFont::systemFontOfSize(size)));
        }
        self.label.setText(Some(&ns(text)));
        let image = if icon.is_empty() {
            None
        } else {
            symbol(icon, size)
        };
        self.image.setImage(image.as_deref());
    }

    /// `frame`: the button's; `gap`: around the face, across and down; `lean`: left free at its inner side.
    pub fn place(&self, frame: CGRect, gap: (CGFloat, CGFloat), lean: (CGFloat, CGFloat)) {
        self.button.setFrame(frame);
        let f = rect(
            gap.0 + lean.0,
            gap.1,
            frame.size.width - 2.0 * gap.0 - lean.0 - lean.1,
            frame.size.height - 2.0 * gap.1,
        );
        self.face.setFrame(f);
        let inside = rect(0.0, 0.0, f.size.width, f.size.height);
        self.label
            .setFrame(rect(2.0, 0.0, f.size.width - 4.0, f.size.height));
        self.image.setFrame(inside);
        let round = UIBezierPath::bezierPathWithRoundedRect_cornerRadius(inside, ROUND);
        self.face.layer().setShadowPath(Some(&round.CGPath()));
    }

    /// The face in the keyboard's own view.
    pub fn seen(&self) -> CGRect {
        let (b, f) = (self.button.frame(), self.face.frame());
        rect(
            b.origin.x + f.origin.x,
            b.origin.y + f.origin.y,
            f.size.width,
            f.size.height,
        )
    }
}

/// The letter, large, over the finger that hides its key.
pub struct Pop {
    head: Retained<UIView>,
    label: Retained<UILabel>,
}

impl Pop {
    pub fn new(mtm: MainThreadMarker) -> Pop {
        let head = UIView::new(mtm);
        head.setUserInteractionEnabled(false);
        head.setHidden(true);
        let layer = head.layer();
        layer.setCornerRadius(11.0);
        layer.setShadowOffset(CGSize::new(0.0, 1.0));
        layer.setShadowRadius(4.0);
        layer.setShadowOpacity(0.3);
        let label = UILabel::new(mtm);
        label.setTextAlignment(NSTextAlignment::Center);
        // SAFETY: a label may have any font
        unsafe { label.setFont(Some(&UIFont::systemFontOfSize(36.0))) };
        head.addSubview(&label);
        Pop { head, label }
    }

    pub fn show(&self, letter: &str, key: CGRect, dark: bool, on: &UIView) {
        let wide = on.bounds().size.width;
        let (w, h) = (key.size.width + 24.0, 54.0);
        let x = (key.origin.x - 12.0).clamp(2.0, (wide - w - 2.0).max(2.0));
        let y = (key.origin.y - h + 6.0).max(0.0);
        self.head.setFrame(rect(x, y, w, h));
        self.label.setFrame(rect(0.0, 0.0, w, h));
        self.label.setText(Some(&ns(letter)));
        self.head
            .setBackgroundColor(Some(&Ground::Letter.color(dark)));
        // SAFETY: a label may have any color
        unsafe { self.label.setTextColor(Some(&Ground::Letter.ink(dark))) };
        on.addSubview(&self.head);
        self.head.setHidden(false);
    }

    pub fn hide(&self) {
        self.head.setHidden(true);
    }
}

/// Fusion's mark (`brand/logo`), drawn: a keyboard has no pictures of its own to load.
pub fn mark(wide: CGFloat, color: &UIColor) -> Retained<UIImage> {
    let size = CGSize::new(wide, wide * 0.75);
    let color = color.retain();
    let draw = RcBlock::new(
        move |_: core::ptr::NonNull<UIGraphicsImageRendererContext>| {
            // (its own drawing is 128 by 96, moved and made larger as the file says)
            let k = wide / 128.0;
            let at = |x: f64, y: f64| CGPoint::new((x * 1.4 - 5.65) * k, (y * 1.4 - 19.55) * k);
            color.set();
            let bars = UIBezierPath::bezierPath();
            for (x, from, to) in [(14.0, 34.0, 62.0), (28.0, 22.0, 74.0), (42.0, 30.0, 66.0)] {
                bars.moveToPoint(at(x, from));
                bars.addLineToPoint(at(x, to));
            }
            bars.setLineWidth(9.0 * 1.4 * k);
            bars.setLineCapStyle(CGLineCap::Round);
            bars.stroke();
            let links = UIBezierPath::bezierPath();
            links.moveToPoint(at(42.0, 48.0));
            for (x, y) in [(64.0, 28.0), (82.0, 56.0), (60.0, 72.0)] {
                links.addLineToPoint(at(x, y));
            }
            links.closePath();
            links.setLineWidth(5.0 * 1.4 * k);
            links.setLineJoinStyle(CGLineJoin::Round);
            links.stroke();
            for (x, y, r) in [(64.0, 28.0, 8.0), (82.0, 56.0, 8.0), (60.0, 72.0, 7.0)] {
                let (c, r) = (at(x, y), r * 1.4 * k);
                UIBezierPath::bezierPathWithOvalInRect(rect(c.x - r, c.y - r, 2.0 * r, 2.0 * r))
                    .fill();
            }
        },
    );
    let r = UIGraphicsImageRenderer::initWithSize(UIGraphicsImageRenderer::alloc(), size);
    // SAFETY: the block draws with the context it's called in, and is done when it returns
    unsafe { r.imageWithActions(RcBlock::as_ptr(&draw)) }
}

/// What stands in place of the keys.
pub struct Pane {
    scroll: Retained<UIScrollView>,
    /// The words to read, and what's under them.
    read: Vec<Retained<UILabel>>,
    /// Each heading with how many of the tiles are under it.
    groups: Vec<(Option<Retained<UILabel>>, usize)>,
    tiles: Vec<Retained<UIButton>>,
    foot: Vec<Retained<UIButton>>,
    busy: Option<Retained<UIActivityIndicatorView>>,
    /// There's more below: shown until it's scrolled to.
    more: Retained<UIImageView>,
}

const TILE: CGFloat = 38.0;
const FOOT: CGFloat = 44.0;
const EDGE: CGFloat = 10.0;
const GAP: CGFloat = 8.0;

impl Pane {
    /// `target`'s `action` is called with the button; its tag counts the tiles, then the buttons along the bottom.
    pub fn new(p: &Panel, on: &UIView, target: &AnyObject, action: Sel) -> Pane {
        let mtm = on.mtm();
        let scroll = UIScrollView::new(mtm);
        scroll.setAlwaysBounceVertical(false);
        on.addSubview(&scroll);
        let words = |text: &str, size: CGFloat, color: &UIColor, bold: bool| {
            let l = UILabel::new(mtm);
            l.setText(Some(&ns(text)));
            l.setNumberOfLines(0);
            let weight = if bold {
                theme::SEMIBOLD
            } else {
                theme::REGULAR
            };
            // SAFETY: a label may have any font and color
            unsafe {
                l.setFont(Some(&UIFont::systemFontOfSize_weight(size, weight)));
                l.setTextColor(Some(color));
            }
            scroll.addSubview(&l);
            l
        };
        let mut read = Vec::new();
        if !p.text.is_empty() {
            read.push(words(&p.text, 17.0, &theme::ink(), false));
        }
        if !p.note.is_empty() {
            read.push(words(&p.note, 13.0, &theme::quiet(), false));
        }
        let mut tiles = Vec::new();
        let mut groups = Vec::new();
        for (name, of) in &p.groups {
            let head = (!name.is_empty()).then(|| {
                let l = words(name, 13.0, &theme::quiet(), true);
                // SAFETY: a constant of UIKit's
                l.setAccessibilityTraits(unsafe { UIAccessibilityTraitHeader }, mtm);
                l
            });
            groups.push((head, of.len()));
            for t in of {
                let b = pill(t, tiles.len(), false, target, action, mtm);
                scroll.addSubview(&b);
                tiles.push(b);
            }
        }
        let foot: Vec<_> = p
            .buttons
            .iter()
            .enumerate()
            .map(|(n, t)| {
                let b = pill(t, tiles.len() + n, true, target, action, mtm);
                on.addSubview(&b);
                b
            })
            .collect();
        let busy = p.busy.then(|| {
            let v = UIActivityIndicatorView::new(mtm);
            v.startAnimating();
            on.addSubview(&v);
            v
        });
        let more = UIImageView::new(mtm);
        more.setImage(symbol("chevron.down.circle.fill", 24.0).as_deref());
        more.setContentMode(UIViewContentMode::Center);
        // SAFETY: a view may have any color
        unsafe { more.setTintColor(Some(&theme::accent())) };
        more.setHidden(true);
        on.addSubview(&more);
        Pane {
            more,
            scroll,
            read,
            groups,
            tiles,
            foot,
            busy,
        }
    }

    /// Who hears that it scrolled.
    pub fn tell(&self, who: &ProtocolObject<dyn UIScrollViewDelegate>) {
        // SAFETY: the keyboard outlives its panel, which forgets it when it goes
        unsafe { self.scroll.setDelegate(Some(who)) };
    }

    /// Show whether there's more below than what's seen.
    pub fn hint(&self) {
        let s = &self.scroll;
        let below = s.contentSize().height - s.contentOffset().y - s.bounds().size.height;
        self.more.setHidden(below < TILE / 2.0);
    }

    pub fn remove(self) {
        // SAFETY: no delegate is needed
        unsafe { self.scroll.setDelegate(None) };
        self.more.removeFromSuperview();
        self.scroll.removeFromSuperview();
        self.foot.iter().for_each(|b| b.removeFromSuperview());
        if let Some(b) = self.busy {
            b.removeFromSuperview();
        }
    }

    pub fn place(&self, at: CGRect) {
        let wide = at.size.width;
        let foot = if self.foot.is_empty() {
            0.0
        } else {
            FOOT + GAP
        };
        let tall = at.size.height - foot;
        self.scroll
            .setFrame(rect(at.origin.x, at.origin.y, wide, tall));
        let room = wide - 2.0 * EDGE;
        let mut y = 4.0;
        for l in &self.read {
            let h = l.sizeThatFits(CGSize::new(room - 8.0, 100_000.0)).height;
            l.setFrame(rect(EDGE + 4.0, y, room - 8.0, h));
            y += h + GAP;
        }
        let mut tiles = self.tiles.iter();
        for (head, n) in &self.groups {
            if let Some(l) = head {
                l.setFrame(rect(EDGE + 4.0, y, room - 8.0, 20.0));
                y += 24.0;
            }
            let mut x = 0.0;
            for b in tiles.by_ref().take(*n) {
                let w = wide_of(b).min(room);
                if x > 0.0 && x + w > room {
                    x = 0.0;
                    y += TILE + GAP;
                }
                b.setFrame(rect(EDGE + x, y, w, TILE));
                x += w + GAP;
            }
            y += TILE + GAP + 2.0;
        }
        self.scroll.setContentSize(CGSize::new(wide, y));
        let side = 40.0;
        self.more.setFrame(rect(
            at.origin.x + wide - side - EDGE,
            at.origin.y + tall - side,
            side,
            side,
        ));
        self.hint();
        // the bottom's buttons share the width by what's on them
        let need: Vec<CGFloat> = self.foot.iter().map(|b| wide_of(b)).collect();
        let sum: CGFloat = need.iter().sum::<CGFloat>().max(1.0);
        let free = room - GAP * (need.len().max(1) - 1) as CGFloat;
        let mut x = EDGE;
        for (b, w) in self.foot.iter().zip(&need) {
            let w = free * w / sum;
            b.setFrame(rect(x, at.origin.y + tall + 2.0, w, FOOT - 4.0));
            x += w + GAP;
        }
        if let Some(b) = &self.busy {
            b.setCenter(CGPoint::new(
                at.origin.x + wide / 2.0,
                at.origin.y + tall / 2.0,
            ));
        }
    }
}

fn wide_of(b: &UIButton) -> CGFloat {
    let l = b
        .titleLabel()
        .map_or(0.0, |l| l.sizeThatFits(CGSize::new(10_000.0, TILE)).width);
    l.ceil() + 28.0
}

fn pill(
    t: &Tile,
    n: usize,
    foot: bool,
    target: &AnyObject,
    action: Sel,
    mtm: MainThreadMarker,
) -> Retained<UIButton> {
    let b = UIButton::new(mtm);
    let (ground, ink) = match (t.main, foot) {
        (true, true) => (theme::main(), theme::white()),
        (true, false) => (theme::source(), theme::source_ink()),
        _ => (theme::tile(), theme::ink()),
    };
    b.setBackgroundColor(Some(&ground));
    b.layer().setCornerRadius(10.0);
    b.setTitle_forState(Some(&ns(&t.label)), objc2_ui_kit::UIControlState::Normal);
    b.setTitleColor_forState(Some(&ink), objc2_ui_kit::UIControlState::Normal);
    if let Some(l) = b.titleLabel() {
        let weight = if t.main {
            theme::SEMIBOLD
        } else {
            theme::REGULAR
        };
        // SAFETY: a label may have any font
        unsafe { l.setFont(Some(&UIFont::systemFontOfSize_weight(16.0, weight))) };
        l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        l.setAdjustsFontSizeToFitWidth(foot);
        l.setMinimumScaleFactor(0.7);
    }
    b.setTag(n as NSInteger);
    // SAFETY: the target has this method, which takes the button
    unsafe {
        b.addTarget_action_forControlEvents(Some(target), action, UIControlEvents::TouchUpInside);
    }
    b
}
