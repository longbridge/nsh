import { untracked } from "nsh";
import type { Card } from "../cards";
import { FocusPlot } from "./FocusPlot";
import { MotionCheck } from "./MotionCheck";
import { PhotoNotes } from "./PhotoNotes";
import { Prices } from "./Prices";
import { Rows } from "./Rows";
import { Sources } from "./Sources";
import { Weather } from "./Weather";

/** The live card of a reply. A row shows other messages as it is reused, so another card is made anew. */
export function SceneCard(props: { card: Card }) {
  return (
    <Each of={[props.card]} key={(card) => card.id}>
      {(item) => {
        const card = untracked(item);
        // Made once more, by a row that comes back, it is no news.
        setTimeout(() => (card.fresh = false), 1200);
        switch (card.kind) {
          case "plot":
            return <FocusPlot card={card} />;
          case "rows":
            return <Rows card={card} />;
          case "weather":
            return <Weather card={card} />;
          case "motion":
            return <MotionCheck card={card} />;
          case "puzzle":
            return <Prices card={card} />;
          case "docs":
            return <Sources card={card} />;
          case "photo":
            return <PhotoNotes card={card} />;
        }
      }}
    </Each>
  );
}
