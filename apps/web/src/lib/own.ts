/**
 * `table[key]` for a key that came from outside (an engine, the network, an agent's text):
 * only the table's own entries, never an inherited property such as `constructor` or
 * `__proto__`.
 */
export const own = <T,>(table: Readonly<Record<string, T>>, key: string): T | undefined => (Object.hasOwn(table, key) ? table[key] : undefined);
