export interface TitleBarInset {
  paddingLeft?: number;
  paddingRight?: number;
}

/**
 * Reserves room in a hidden title bar for the platform's window controls.
 * Web and non-desktop report zero insets and keep their normal padding.
 */
export function titleBarPadding(bar: { left?: number | null; right?: number | null } | null | undefined): TitleBarInset {
  const left = Math.max(0, Number(bar?.left ?? 0) || 0);
  const right = Math.max(0, Number(bar?.right ?? 0) || 0);
  const inset: TitleBarInset = {};
  if (left > 0) inset.paddingLeft = Math.max(left + 8, 16);
  if (right > 0) inset.paddingRight = Math.max(right + 8, 16);
  return inset;
}
