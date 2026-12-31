// Number semantics: formatting, integer conversions, bitwise operators.
print(`${0.1 + 0.2}`);
print(`${1 / 0} ${-1 / 0} ${0 / 0}`);
print(`${1e21} ${123456789012} ${-0}`);
print(`${2 ** 10} ${7 % 3} ${-7 % 3} ${7.5 % 2}`);

let big = 2147483647;
big += 1;
print("no wrapping: " + big + " " + (big | 0));

const q = -7;
print(`division is exact: ${q / 2} ${Math.trunc(q / 2)} ${q % 2}`);

print(`truncation: ${3.99 | 0} ${-3.99 | 0} ${4294967297 | 0} ${NaN | 0}`);
print(`large integers: ${4294967296 + 5} ${2 ** 53 + 1}`);
print(`bitwise on number: ${5 | 2} ${-1 >>> 0} ${1 << 31} ${~5}`);
print(`shift count is mod 32: ${1 << 40}`);
print(`Number(): ${Number("  42 ")} ${Number("0x10")} ${Number("12px")} ${+"3.5"}`);
print(`String(): ${String(true)} ${String(-9007199254740993)}`);
