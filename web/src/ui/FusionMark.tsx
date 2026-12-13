// The Fusion mark (the infinity loop) drawn inline, so it follows the app's own look: the accent colour the user
// picked (--fu-accent, or currentColor) and the scheme chosen in Appearance (light-dark() in fusion.css reads
// the page's colour-scheme, not only the system's). The path is brand/build.mjs's MARK: change it there first.
// docs/STYLE_GUIDE.md says where the mark goes and where it doesn't.
export const MARK_PATH = 'M 100,50 C 77,15 55,5 32,18 C -5,39 12,89 44,83 C 67,79 83,53 100,30 C 117,7 145,8 164,24 C 193,49 174,88 146,83 C 125,80 112,64 100,50';

/** The bare mark, `size` px wide (it is twice as wide as it is tall). Decorative unless given a label. */
export function FusionMark({size = 36, label, className}: {size?: number; label?: string; className?: string}) {
  return (
    <svg className={'fu-mark' + (className ? ' ' + className : '')} width={size} height={size / 2} viewBox="0 0 192 96"
      role={label ? 'img' : undefined} aria-label={label} aria-hidden={label ? undefined : true} focusable="false">
      <path transform="translate(1.25 0.1)" d={MARK_PATH} fill="none" stroke="currentColor" strokeWidth={15}
        strokeLinecap="round" strokeLinejoin="round" pathLength={1} />
    </svg>
  );
}

/** The startup screen while Fusion checks who is signed in: the mark tracing its loop (still when motion is
 * reduced) over S2's progress circle's label, so screen readers hear what's happening. */
export function FusionStartup({label = 'Opening Fusion'}: {label?: string}) {
  return (
    <div className="fu-startup" role="status" aria-live="polite">
      <FusionMark size={96} className="fu-mark-trace" />
      <span className="fu-startup-label">{label}</span>
    </div>
  );
}
