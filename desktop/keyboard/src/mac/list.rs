//! The list of suggestions: a small panel beside the text, which never takes the keys from the app you're in.

use fusion_dictionary::typing::Pick;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSFont, NSLineBreakMode, NSPanel, NSPopUpMenuWindowLevel, NSScreen, NSTextField, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};

const ROW: f64 = 24.0;
const PAD: f64 = 6.0;
const WIDE: f64 = 420.0;
const HINT: f64 = 120.0;

define_class!(
    // SAFETY: NSView has no rules for subclasses beyond its main thread; there's no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionSuggestions"]
    struct Rows;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Rows {}

    impl Rows {
        // the labels on top don't take the click
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, _at: NSPoint) -> Option<Retained<NSView>> {
            Some(self.retain_view())
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let row = ((self.bounds().size.height - PAD - at.y) / ROW).floor();
            if row >= 0.0 {
                super::input::clicked(row as usize);
            }
        }
    }
);

impl Rows {
    fn new(mtm: MainThreadMarker) -> Retained<Rows> {
        // SAFETY: NSView's plain initializer.
        unsafe { msg_send![Rows::alloc(mtm), init] }
    }

    fn retain_view(&self) -> Retained<NSView> {
        use objc2::Message;
        let view: &NSView = self;
        view.retain()
    }
}

pub struct List {
    panel: Retained<NSPanel>,
    rows: Retained<Rows>,
    mtm: MainThreadMarker,
}

impl List {
    pub fn new(mtm: MainThreadMarker) -> List {
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDE, ROW)),
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            true,
        );
        // SAFETY: this Retained owns it, so closing mustn't release it as well.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSPopUpMenuWindowLevel);
        panel.setHasShadow(true);
        panel.setHidesOnDeactivate(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
        panel.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
        let rows = Rows::new(mtm);
        panel.setContentView(Some(&rows));
        List { panel, rows, mtm }
    }

    pub fn hide(&self) {
        self.panel.orderOut(None);
    }

    /// Shows `picks` below (or above, at the bottom of the screen) the line of text at `line`, number `at` chosen.
    pub fn show(&self, picks: &[Pick], at: Option<usize>, line: NSRect) {
        if picks.is_empty() {
            return self.hide();
        }
        let tall = picks.len() as f64 * ROW + 2.0 * PAD;
        for v in self.rows.subviews().iter() {
            v.removeFromSuperview();
        }
        for (i, p) in picks.iter().enumerate() {
            let chosen = at == Some(i);
            let y = tall - PAD - (i as f64 + 1.0) * ROW;
            let hint = if p.hint.is_empty() { 0.0 } else { HINT };
            if chosen {
                self.label("", PAD, y, WIDE - 2.0 * PAD, ROW, chosen, false);
            }
            self.label(&one_line(&p.text, 200), PAD + 6.0, y + 3.0, WIDE - 2.0 * PAD - 12.0 - hint, ROW - 6.0, chosen, false);
            if hint > 0.0 {
                self.label(&one_line(&p.hint, 60), WIDE - PAD - 6.0 - hint, y + 3.0, hint, ROW - 6.0, chosen, true);
            }
        }
        let mut origin = NSPoint::new(line.origin.x, line.origin.y - tall - 4.0);
        if let Some(screen) = self.screen(line.origin) {
            let (left, bottom) = (screen.origin.x, screen.origin.y);
            if origin.y < bottom {
                origin.y = line.origin.y + line.size.height + 4.0;
            }
            origin.x = origin.x.min(left + screen.size.width - WIDE).max(left);
        }
        self.panel.setFrame_display(NSRect::new(origin, NSSize::new(WIDE, tall)), true);
        self.panel.orderFrontRegardless();
    }

    fn screen(&self, at: NSPoint) -> Option<NSRect> {
        let inside =
            |r: NSRect| at.x >= r.origin.x && at.x <= r.origin.x + r.size.width && at.y >= r.origin.y && at.y <= r.origin.y + r.size.height;
        NSScreen::screens(self.mtm).iter().find(|s| inside(s.frame())).map(|s| s.visibleFrame())
    }

    #[expect(clippy::too_many_arguments, reason = "a place and a look, used three times above")]
    fn label(&self, text: &str, x: f64, y: f64, w: f64, h: f64, chosen: bool, hint: bool) {
        let l = NSTextField::labelWithString(&NSString::from_str(text), self.mtm);
        l.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
        l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        l.setFont(Some(&NSFont::systemFontOfSize(if hint { 11.0 } else { 13.0 })));
        let ink = match (chosen, hint) {
            (true, _) => NSColor::alternateSelectedControlTextColor(),
            (false, true) => NSColor::secondaryLabelColor(),
            (false, false) => NSColor::labelColor(),
        };
        l.setTextColor(Some(&ink));
        if chosen && text.is_empty() {
            l.setBackgroundColor(Some(&NSColor::selectedContentBackgroundColor()));
            l.setDrawsBackground(true);
        }
        self.rows.addSubview(&l);
    }
}

fn one_line(text: &str, most: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(most).collect()
}
