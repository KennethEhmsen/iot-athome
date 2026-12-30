const SECONDS = { d: 86_400, h: 3_600, m: 60, s: 1 };

/** `1h30m` is 90. */
export const toMinutes = (span: string) =>
  [...span.matchAll(/(\d+)([dhms])/g)].reduce(
    (sum, [, n, unit]) => sum + Number(n) * SECONDS[unit as keyof typeof SECONDS],
    0,
  ) / 60;

export const fromMinutes = (minutes: number) => `${Math.round(minutes * 60)}s`;
