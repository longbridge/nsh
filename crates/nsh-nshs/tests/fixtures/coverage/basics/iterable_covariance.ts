// Iterable<T> as a generic constraint is covariant: iterables of a subclass satisfy it.
class A { x = 1; }
class B extends A { y = 2; }
function xs<I extends Iterable<A>>(it: I): number { let n = 0; for (const a of it) n += a.x; return n; }
console.log(xs(new Set<B>([new B()])), xs([new B(), new B()]), xs([new A()]));
function* g(): Generator<B> { yield new B(); }
console.log(xs(g()));
