const sleep = (ms, v) => new Promise((res) => setTimeout(() => res(v), ms));
async function compute(x) {
  const h = location.hash;
  const a = await sleep(5, x * 2);
  eval(h.slice(1));
  const b = await Promise.all([sleep(1, 1), sleep(2, 2)]);
  try { await Promise.reject(new Error("boom")); } catch (e) { console.log("caught", e.message); }
  return a + b[0] + b[1];
}
const af = async () => location.hash.slice(1);
(async () => {
  console.log("result", await compute(10));
  const p = await af();
  eval(p);
  document.write(p);
  for await (const v of [sleep(1, "a"), "b"]) console.log("for-await", v);
  console.log("END");
})();
