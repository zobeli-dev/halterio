/**
 * Emptying a Durable Object for good, when its person's account is deleted
 * (docs/design/account-deletion.md §5).
 *
 * A request may still be at work in it: waiting for its body, or for another
 * object. What it writes afterwards would be there for ever, in a room nobody
 * can name any more. So once whoever asked has their answer, the object is
 * emptied again, with nothing else let in, and starts anew: all that was
 * under way in it ends there.
 */

/** End everything that is under way in this object, after `empty` once more. */
export const startAnew = (ctx: DurableObjectState, why: string, empty: () => Promise<unknown>): void => {
  setTimeout(() => {
    void ctx.blockConcurrencyWhile(async () => {
      await empty();
      await ctx.storage.sync();
      ctx.abort(why);
    });
  }, 0);
};

/** Delete all this object has. */
export const eraseObject = async (ctx: DurableObjectState, why: string): Promise<void> => {
  const empty = async () => {
    await ctx.storage.deleteAlarm();
    await ctx.storage.deleteAll();
  };
  await empty();
  await ctx.storage.sync();
  startAnew(ctx, why, empty);
};
