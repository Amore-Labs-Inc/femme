// For the tests: a `Response` that is known to be read to its end, however busy the computer is.
export const reads = () => {
  let open = 0;
  const till = (p) => { open++; return p.finally(() => open--); };
  class Read extends Response {
    arrayBuffer() { return till(super.arrayBuffer()); }
    text() { return till(super.text()); }
    clone() { return Object.setPrototypeOf(super.clone(), Read.prototype); }
  }
  /** Resolves when nothing is being read any more, and what waited for it has run. */
  const settle = async () => {
    for (let idle = 0; idle < 5; idle = open ? 0 : idle + 1) await new Promise((r) => setTimeout(r, 1));
  };
  return { Response: Read, settle };
};
