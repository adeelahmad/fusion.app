// The Fusion mark ("Signal to graph": three sound bars running into three linked nodes) drawn inline, so it follows
// the app's own look: the accent colour the user picked (--fu-accent, or currentColor) and the scheme chosen in
// Appearance (light-dark() in fusion.css reads the page's colour-scheme, not only the system's). The shapes are
// brand/build.mjs's MARK_*: change them there first. docs/STYLE_GUIDE.md says where the mark goes and where it doesn't.
export const MARK_BARS = 'M14 34v28M28 22v52M42 30v36';
export const MARK_LINKS = 'M42 48 64 28 82 56 60 72Z';
export const MARK_NODES: [number, number, number][] = [[64, 28, 8], [82, 56, 8], [60, 72, 7]];

/** The bare mark, `size` px wide (it is 4:3, a little wider than tall). Decorative unless given a label. */
export function FusionMark({size = 36, label, className}: {size?: number; label?: string; className?: string}) {
  return (
    <svg className={'fu-mark' + (className ? ' ' + className : '')} width={size} height={size * 0.75} viewBox="8 16 84 63"
      role={label ? 'img' : undefined} aria-label={label} aria-hidden={label ? undefined : true} focusable="false">
      <path d={MARK_BARS} fill="none" stroke="currentColor" strokeWidth={9} strokeLinecap="round" pathLength={1} />
      <path d={MARK_LINKS} fill="none" stroke="currentColor" strokeWidth={5} strokeLinejoin="round" pathLength={1} />
      {MARK_NODES.map(([cx, cy, r]) => <circle key={cx} cx={cx} cy={cy} r={r} fill="currentColor" />)}
    </svg>
  );
}

/** The startup screen while Fusion checks who is signed in: the mark drawing itself, sound bars then links
 * then nodes (still when motion is reduced), over S2's progress circle's label, so screen readers hear what's happening. */
export function FusionStartup({label = 'Opening Fusion'}: {label?: string}) {
  return (
    <div className="fu-startup" role="status" aria-live="polite">
      <FusionMark size={96} className="fu-mark-trace" />
      <span className="fu-startup-label">{label}</span>
    </div>
  );
}
