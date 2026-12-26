// At speed 0 the demo schedules its scripted steps as microtasks. Yield once
// to let the entire chain drain, including steps queued by another step.
export const settle = () => new Promise<void>((resolve) => setImmediate(resolve));
