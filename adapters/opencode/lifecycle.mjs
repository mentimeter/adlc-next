import { rmSync } from "node:fs";

// Keep retired copies alive until their calls finish, for 10 minutes at most.
export function copyLifecycle(owners) {
  const old = new Set();
  const close = copy => {
    if (copy.closed) return;
    copy.closed = true;
    old.delete(copy), clearTimeout(copy.timer);
    for (const [key, owner] of owners) if (owner === copy) owners.delete(key);
    copy.adlc.close();
    if (copy.file) rmSync(copy.file, { force: true });
  };
  const release = copy => !--copy.busy && old.has(copy) && close(copy);
  const retire = copy => {
    old.add(copy);
    (copy.timer = setTimeout(close, 600000, copy)).unref?.();
    if (!copy.busy) close(copy);
  };
  return { old, close, release, retire };
}
