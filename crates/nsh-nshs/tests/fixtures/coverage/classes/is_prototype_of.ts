// `isPrototypeOf`.
export {};
class A {}
class B extends A {}
console.log(A.isPrototypeOf(B), Object.prototype.isPrototypeOf.call(A.prototype, new B()), Object.prototype.isPrototypeOf.call({}, {}));
const is = Object.prototype.isPrototypeOf;
console.log(is.call(B.prototype, new B()));
console.log(Object.prototype.isPrototypeOf.call(Object.prototype, {}));
