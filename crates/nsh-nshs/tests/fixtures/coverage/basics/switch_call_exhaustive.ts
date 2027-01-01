// A switch over a call's literal union with a case for each value: its
// end is not reached (TypeScript checks the discriminant's type).
type Phase = "idle" | "sent" | "done";
let ph: Phase = "sent";
const phase = (): Phase => ph;
const message = (): { label: string } => {
  switch (phase()) {
    case "idle":
      return { label: "i" };
    case "sent":
      return { label: "s" };
    case "done":
      return { label: "d" };
  }
};
console.log(message().label);
ph = "done";
console.log(message().label);
