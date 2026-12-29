import { mount, View } from "nsh";
import { createCard } from "../../demos/chat/cards";
import { SceneCard } from "../../demos/chat/scenes";
import { Citation } from "../../demos/chat/scenes/Sources";

// Two parts of an AI Chat reply alone, for the Tab key to go through: a
// source's number in the text, then the photo with its parts.
mount(() => {
  const photo = createCard("photo", false);
  return (
    <View class="flex-1 max-w-md gap-4 bg-background p-6">
      <Citation n={1} />
      <SceneCard card={photo} />
    </View>
  );
});
