/** Runs `work` over every item, at most `limit` at once; one that fails does not stop the others. */
export async function allSettledLimited<T>(items: readonly T[], limit: number, work: (item: T) => Promise<void>) {
  const left = [...items];
  await Promise.all(Array.from({ length: Math.min(limit, left.length) }, async () => {
    while (left.length) { try { await work(left.shift()!); } catch { /* Its own caller says what a failure means. */ } }
  }));
}
