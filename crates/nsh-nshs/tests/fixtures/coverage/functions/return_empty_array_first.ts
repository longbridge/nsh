// `return []` before the other returns: typed by them (`never[]` in
// TypeScript, absorbed by the other array types).
interface Row {
  id: number;
}
const ALL: Row[] = [{ id: 1 }, { id: 2 }];
function rows(empty: boolean) {
  const data = () => {
    if (empty) return [];
    const list = [...ALL];
    return list;
  };
  return data().map((r) => r.id).join(",");
}
console.log(rows(false));
console.log(rows(true).length);
function names(b: boolean) {
  if (b) return [];
  return ["x"];
}
console.log(names(true).length, names(false)[0]);
