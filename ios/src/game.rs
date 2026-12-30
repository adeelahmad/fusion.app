//! What the games need besides the other screens' views (ADR-224): the person's own AI drawn, a card to swipe, pictures
//! to take the wrong ones out of, and large buttons. Which question and what an answer does: `rust/phone/src/games.rs`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use fusion_phone::page::{Act, Button, Card, Odd, Pal};
use objc2::rc::{Retained, Weak};
use objc2::runtime::Bool;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_core_foundation::{CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGLineCap, CGLineJoin};
use objc2_foundation::NSObjectProtocol;
use objc2_ui_kit::{
    NSObjectUIAccessibility, NSTextAlignment, UIBezierPath, UIColor, UIControlEvents,
    UIGestureRecognizerState, UIGraphicsImageRenderer, UIGraphicsImageRendererContext, UIImage,
    UIImageView, UIPanGestureRecognizer, UIStackViewAlignment, UIStackViewDistribution, UIView,
    UIViewContentMode,
};

use crate::draw::{self, button, doing, fill, label, sized, stack};
use crate::page::PageView;
use crate::platform::ns;
use crate::{media, theme};

/// How far a card goes before letting go of it is an answer.
const FAR: CGFloat = 90.0;

fn rect(x: CGFloat, y: CGFloat, w: CGFloat, h: CGFloat) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

fn rgb(c: u32) -> Retained<UIColor> {
    let part = |shift: u32| CGFloat::from((c >> shift) & 0xff) / 255.0;
    UIColor::colorWithRed_green_blue_alpha(part(16), part(8), part(0), 1.0)
}

fn colour(name: &str) -> u32 {
    match name {
        "sun" => 0xFFCB3D,
        "mint" => 0x4FC3A1,
        "sky" => 0x7C9BFF,
        "pink" => 0xFF8FB8,
        _ => 0xFF6B4A,
    }
}

/// Its body on a sheet of 120 by 130, as `web/src/games/Pal.tsx` has it: where it starts, then a curve to each third
/// point by way of the two before it.
fn body(shape: &str) -> &'static [(f64, f64)] {
    match shape {
        "block" => &[
            (38.0, 30.0),
            (52.0, 30.0),
            (67.0, 30.0),
            (82.0, 30.0),
            (96.7, 30.0),
            (104.0, 37.3),
            (104.0, 52.0),
            (104.0, 69.0),
            (104.0, 87.0),
            (104.0, 104.0),
            (104.0, 117.3),
            (97.3, 124.0),
            (84.0, 124.0),
            (68.0, 124.0),
            (52.0, 124.0),
            (36.0, 124.0),
            (22.7, 124.0),
            (16.0, 117.3),
            (16.0, 104.0),
            (16.0, 87.0),
            (16.0, 69.0),
            (16.0, 52.0),
            (16.0, 37.3),
            (23.3, 30.0),
            (38.0, 30.0),
        ],
        "cloud" => &[
            (36.0, 40.0),
            (40.0, 24.0),
            (80.0, 24.0),
            (84.0, 40.0),
            (104.0, 40.0),
            (112.0, 62.0),
            (102.0, 76.0),
            (114.0, 92.0),
            (104.0, 118.0),
            (84.0, 118.0),
            (76.0, 128.0),
            (44.0, 128.0),
            (36.0, 118.0),
            (16.0, 118.0),
            (6.0, 92.0),
            (18.0, 76.0),
            (8.0, 62.0),
            (16.0, 40.0),
            (36.0, 40.0),
        ],
        _ => &[
            (60.0, 26.0),
            (88.0, 26.0),
            (106.0, 54.0),
            (106.0, 84.0),
            (106.0, 112.0),
            (86.0, 124.0),
            (60.0, 124.0),
            (34.0, 124.0),
            (14.0, 112.0),
            (14.0, 84.0),
            (14.0, 54.0),
            (32.0, 26.0),
            (60.0, 26.0),
        ],
    }
}

fn drawn(p: &Pal, wide: CGFloat) -> Retained<UIImage> {
    let k = wide / 120.0;
    let (shape, skin, full) = (p.shape.clone(), rgb(colour(&p.colour)), p.full);
    let draw = RcBlock::new(
        move |_: core::ptr::NonNull<UIGraphicsImageRendererContext>| {
            let at = |x: f64, y: f64| CGPoint::new(x * k, y * k);
            let line = |points: &[(f64, f64)], thick: f64| {
                let l = UIBezierPath::bezierPath();
                for (i, (x, y)) in points.iter().enumerate() {
                    if i == 0 {
                        l.moveToPoint(at(*x, *y));
                    } else {
                        l.addLineToPoint(at(*x, *y));
                    }
                }
                l.setLineWidth(thick * k);
                l.setLineCapStyle(CGLineCap::Round);
                l.setLineJoinStyle(CGLineJoin::Round);
                l.stroke();
            };
            let dot = |x: f64, y: f64, rx: f64, ry: f64| {
                let r = rect((x - rx) * k, (y - ry) * k, 2.0 * rx * k, 2.0 * ry * k);
                UIBezierPath::bezierPathWithOvalInRect(r).fill();
            };
            let ink = rgb(0x0014_141A);
            // (feet, feelers, body, what it learned today, eyes, mouth)
            ink.set();
            line(&[(34.0, 120.0), (34.0, 126.0)], 7.0);
            line(&[(86.0, 120.0), (86.0, 126.0)], 7.0);
            skin.set();
            line(&[(48.0, 34.0), (36.0, 12.0)], 6.0);
            line(&[(72.0, 34.0), (86.0, 14.0)], 6.0);
            dot(36.0, 10.0, 8.0, 8.0);
            dot(87.0, 12.0, 8.0, 8.0);
            let b = UIBezierPath::bezierPath();
            let points = body(&shape);
            b.moveToPoint(at(points[0].0, points[0].1));
            for c in points[1..].as_chunks::<3>().0 {
                b.addCurveToPoint_controlPoint1_controlPoint2(
                    at(c[2].0, c[2].1),
                    at(c[0].0, c[0].1),
                    at(c[1].0, c[1].1),
                );
            }
            b.closePath();
            b.fill();
            UIColor::colorWithWhite_alpha(1.0, 0.42).set();
            let level = 126.0 - full.clamp(0.0, 1.0) * 70.0;
            let belly = UIBezierPath::bezierPathWithRect(rect(0.0, level * k, wide, 130.0 * k));
            // (only inside its body: what's drawn after is on top of that anyway)
            b.addClip();
            belly.fill();
            UIColor::whiteColor().set();
            dot(44.0, 70.0, 12.0, 13.0);
            dot(78.0, 70.0, 12.0, 13.0);
            ink.set();
            dot(46.0, 72.0, 6.0, 6.0);
            dot(76.0, 72.0, 6.0, 6.0);
            line(
                &[
                    (50.0, 92.0),
                    (55.0, 95.5),
                    (61.0, 97.0),
                    (67.0, 95.5),
                    (72.0, 92.0),
                ],
                4.5,
            );
        },
    );
    let size = CGSize::new(wide, wide * 130.0 / 120.0);
    let r = UIGraphicsImageRenderer::initWithSize(UIGraphicsImageRenderer::alloc(), size);
    // SAFETY: the block draws with the context it's called in, and is done when it returns
    unsafe { r.imageWithActions(RcBlock::as_ptr(&draw)) }
}

/// The person's AI and what it says, beside it. It's as large as it has grown.
pub fn pal(p: &Pal, page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let wide = 64.0 + 76.0 * p.grown.clamp(0.0, 1.0);
    let v = UIImageView::new(mtm);
    v.setImage(Some(&drawn(p, wide)));
    v.setContentMode(UIViewContentMode::ScaleAspectFit);
    sized(&v, Some(wide), Some(wide * 130.0 / 120.0));
    draw::give(&v, 1000.0);
    let words = stack(true, 2.0, mtm);
    if !p.name.is_empty() {
        words.addArrangedSubview(&label(
            &p.name,
            &theme::font(20.0, theme::HEAVY),
            &theme::ink(),
            mtm,
        ));
    }
    words.addArrangedSubview(&label(
        &p.says,
        &theme::font(16.0, theme::REGULAR),
        &theme::ink(),
        mtm,
    ));
    let line = stack(false, 14.0, mtm);
    line.setAlignment(UIStackViewAlignment::Center);
    line.addArrangedSubview(&v);
    line.addArrangedSubview(&words);
    let all = UIView::new(mtm);
    fill(&all, &line, 0.0, 6.0);
    all
}

pub struct Swiped {
    card: Card,
    page: Weak<PageView>,
    /// It was answered: a second swipe while it goes says nothing.
    done: Cell<bool>,
}

define_class!(
    // SAFETY: UIView has no subclassing requirements that matter here, and SwipeCard has no Drop.
    #[unsafe(super(UIView))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionSwipeCard"]
    #[ivars = Swiped]
    pub struct SwipeCard;

    unsafe impl NSObjectProtocol for SwipeCard {}

    impl SwipeCard {
        #[unsafe(method(dragged:))]
        fn dragged(&self, g: &UIPanGestureRecognizer) {
            let at = g.translationInView(self.superview().as_deref());
            let up = -at.y > at.x.abs();
            match g.state() {
                UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed => {
                    let (s, c) = (at.x / 14.0).to_radians().sin_cos();
                    self.setTransform(CGAffineTransform {
                        a: c,
                        b: s,
                        c: -s,
                        d: c,
                        tx: at.x,
                        ty: at.y.min(0.0),
                    });
                }
                UIGestureRecognizerState::Ended => {
                    let far = if up { -at.y > FAR } else { at.x.abs() > FAR };
                    let card = &self.ivars().card;
                    if far && !self.ivars().done.get() {
                        self.setAlpha(0.35);
                        self.answer(if up {
                            &card.up
                        } else if at.x > 0.0 {
                            &card.right
                        } else {
                            &card.left
                        });
                    } else {
                        self.back();
                    }
                }
                _ => self.back(),
            }
        }

        /// A drag that starts downwards is the screen's own: it scrolls.
        #[unsafe(method(gestureRecognizerShouldBegin:))]
        fn should_begin(&self, g: &objc2_ui_kit::UIGestureRecognizer) -> Bool {
            let Some(pan) = g.downcast_ref::<UIPanGestureRecognizer>() else {
                return Bool::YES;
            };
            let v = pan.velocityInView(Some(self));
            Bool::new(v.x.abs() > v.y.abs() || v.y < 0.0)
        }
    }
);

impl SwipeCard {
    fn back(&self) {
        self.setTransform(CGAffineTransform {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        });
    }

    fn answer(&self, act: &Act) {
        self.ivars().done.set(true);
        if let Some(p) = self.ivars().page.load() {
            p.act(act);
        }
    }
}

/// The question's card, and a button for each way it can go (a swipe is never the only one).
pub fn swipe(card: &Card, page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let ivars = Swiped {
        card: card.clone(),
        page: Weak::new(page),
        done: Cell::new(false),
    };
    let this = SwipeCard::alloc(mtm).set_ivars(ivars);
    // SAFETY: UIView's init, on a freshly allocated view
    let view: Retained<SwipeCard> = unsafe { msg_send![super(this), init] };
    let inner = draw::boxed(&theme::line(), 1.0, 24.0, &view);
    let s = stack(true, 10.0, mtm);
    if let Some(path) = &card.picture {
        let v = UIImageView::new(mtm);
        v.setBackgroundColor(Some(&theme::chip()));
        // (whole: what's asked about may be at its edge)
        v.setContentMode(UIViewContentMode::ScaleAspectFit);
        v.setClipsToBounds(true);
        v.layer().setCornerRadius(14.0);
        sized(&v, None, Some(280.0));
        v.setIsAccessibilityElement(true, mtm);
        v.setAccessibilityLabel(Some(&ns(&format!("Picture: {}", card.note))), mtm);
        media::show(path, &v);
        s.addArrangedSubview(&v);
    }
    let words = [
        (&card.title, theme::font(24.0, theme::HEAVY), theme::ink()),
        (&card.text, theme::font(18.0, theme::REGULAR), theme::ink()),
        (
            &card.note,
            theme::font(14.0, theme::REGULAR),
            theme::quiet(),
        ),
    ];
    for (text, font, ink) in &words {
        if !text.is_empty() {
            let l = label(text, font, ink, mtm);
            l.setTextAlignment(NSTextAlignment::Center);
            s.addArrangedSubview(&l);
        }
    }
    if let Some(a) = &card.hear {
        s.addArrangedSubview(&keyed("Play", true, a, page));
    }
    fill(&inner, &s, 16.0, 16.0);
    if !card.asks() {
        return Retained::into_super(view);
    }
    // SAFETY: SwipeCard has dragged:, which takes the recognizer; the view it's on is its target
    let pan = unsafe {
        UIPanGestureRecognizer::initWithTarget_action(
            UIPanGestureRecognizer::alloc(mtm),
            Some(&view),
            Some(sel!(dragged:)),
        )
    };
    view.addGestureRecognizer(&pan);
    let all = stack(true, 14.0, mtm);
    all.addArrangedSubview(&view);
    let line = stack(false, 10.0, mtm);
    line.setDistribution(UIStackViewDistribution::FillEqually);
    line.addArrangedSubview(&keyed("No", true, &card.left, page));
    line.addArrangedSubview(&keyed("Yes", true, &card.right, page));
    all.addArrangedSubview(&line);
    all.addArrangedSubview(&keyed("Not sure", false, &card.up, page));
    let v = UIView::new(mtm);
    fill(&v, &all, 0.0, 6.0);
    v
}

fn keyed(text: &str, main: bool, act: &Act, page: &PageView) -> Retained<objc2_ui_kit::UIButton> {
    let (act, to) = (act.clone(), Weak::new(page));
    let (ground, ink) = if main {
        (theme::main(), theme::white())
    } else {
        (theme::chip(), theme::ink())
    };
    let b = button(text, Some(&ground), &ink, page.mtm(), move || {
        if let Some(p) = to.load() {
            p.act(&act);
        }
    });
    sized(&b, None, None);
    b.heightAnchor()
        .constraintGreaterThanOrEqualToConstant(54.0)
        .setActive(true);
    b
}

/// Large buttons, two beside each other.
pub fn keys(all: &[Button], page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let rows = stack(true, 10.0, mtm);
    for two in all.chunks(2) {
        let line = stack(false, 10.0, mtm);
        line.setDistribution(UIStackViewDistribution::FillEqually);
        for b in two {
            line.addArrangedSubview(&keyed(&b.label, b.main, &b.act, page));
        }
        rows.addArrangedSubview(&line);
    }
    let v = UIView::new(mtm);
    fill(&v, &rows, 0.0, 4.0);
    v
}

/// Pictures in lines of three: a tap takes one out or puts it back, and the button under them says what's kept.
pub fn odd(o: &Odd, page: &PageView) -> Retained<UIView> {
    let mtm = page.mtm();
    let out: Rc<RefCell<Vec<i64>>> = Rc::default();
    let all = stack(true, 12.0, mtm);
    let (told, to, chosen) = (o.clone(), Weak::new(page), out.clone());
    let save = button(
        &o.label(0),
        Some(&theme::main()),
        &theme::white(),
        mtm,
        move || {
            if let Some(p) = to.load() {
                p.act(&Act::Do {
                    tell: told.left_out(&chosen.borrow()),
                    said: told.said.clone(),
                    undo: Some(told.undo.clone()),
                });
            }
        },
    );
    save.heightAnchor()
        .constraintGreaterThanOrEqualToConstant(54.0)
        .setActive(true);
    for three in o.all.chunks(if o.all.len() <= 4 { 2 } else { 3 }) {
        let line = stack(false, 8.0, mtm);
        line.setDistribution(UIStackViewDistribution::FillEqually);
        for (find, path, from) in three {
            let v = UIImageView::new(mtm);
            v.setBackgroundColor(Some(&theme::chip()));
            v.setContentMode(UIViewContentMode::ScaleAspectFill);
            v.setClipsToBounds(true);
            v.layer().setCornerRadius(14.0);
            sized(&v, None, Some(if o.all.len() <= 4 { 150.0 } else { 108.0 }));
            media::show(path, &v);
            let c = draw::one_button(&v, 0.0, 0.0, from);
            let (find, out, o) = (*find, out.clone(), o.clone());
            let (one, save) = (Weak::new(&*c), Weak::new(&*save));
            c.addAction_forControlEvents(
                &doing(mtm, move || {
                    let (Some(c), Some(save)) = (one.load(), save.load()) else {
                        return;
                    };
                    let mut l = out.borrow_mut();
                    let gone = !l.contains(&find);
                    if gone {
                        l.push(find);
                    } else {
                        l.retain(|f| *f != find);
                    }
                    c.setAlpha(if gone { 0.3 } else { 1.0 });
                    let said = if gone { "Taken out" } else { "" };
                    c.setAccessibilityValue(Some(&ns(said)), c.mtm());
                    if let Some(k) = save.configuration() {
                        k.setTitle(Some(&ns(&o.label(l.len()))));
                        save.setConfiguration(Some(&k));
                    }
                }),
                UIControlEvents::TouchUpInside,
            );
            line.addArrangedSubview(&c);
        }
        all.addArrangedSubview(&line);
    }
    all.addArrangedSubview(&save);
    let v = UIView::new(mtm);
    fill(&v, &all, 0.0, 4.0);
    v
}
