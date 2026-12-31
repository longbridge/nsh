// A subclass that exists only as an instance of a generic class, made after
// the call that may run its method was checked.
class A { m() { return "A"; } }
class B<T> extends A { constructor(public t?: T) { super(); } m() { return "B"; } }
function f(a: A) { return a.m(); }
function g() { return new B<number>(); }
console.log(f(new A()), f(g()));
