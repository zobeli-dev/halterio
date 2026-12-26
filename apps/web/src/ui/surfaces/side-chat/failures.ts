// What went wrong starting side chats, kept outside the tabs: the list tab and the tab
// chips read it (index.ts `useTab` is not inside the surface's component).
//   - `listFailures`: the list's failure line, per session. A fork that fails for good
//     hands its sentence to the session's one list tab and closes itself.
//   - `cutOffs`: forks cut off on the way, by fork id (logic.ts `forkMayHaveLanded`): the
//     tab offers Try again, and its chip stops spinning.

import { createStore, type Store } from "../../../lib/store";

function keyed(): { store: Store<ReadonlyMap<string, string>>; set(key: string, value: string | undefined): void } {
  const store = createStore<ReadonlyMap<string, string>>(new Map());
  return {
    store,
    set(key, value) {
      store.update((all) => {
        if (all.get(key) === value) return all;
        const next = new Map(all);
        if (value === undefined) next.delete(key);
        else next.set(key, value);
        return next;
      });
    },
  };
}

export const listFailures = keyed();
export const cutOffs = keyed();
