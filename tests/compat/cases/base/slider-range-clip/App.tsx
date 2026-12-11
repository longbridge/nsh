import { mount, Text, View } from "nsh";
import { Slider } from "nsh/base";

const examples = [
  { label: "A", title: "A. Shared clip", detail: "indicatorClass: overflow-hidden" },
  { label: "B", title: "B. No clip", detail: "Default indicator and range structure" },
  { label: "C", title: "C. Independent clip", detail: "rangeClipClass: rounded-full" },
];

mount(() => (
  <View style={{ flex: 1, padding: 28, gap: 14, backgroundColor: "#f1f5f9" }}>
    <Text style={{ color: "#0f172a", fontSize: 26 }}>Slider range clipping</Text>
    <Text style={{ color: "#475569", fontSize: 15 }}>Same value and dimensions in all three sliders: 55%, 12 pt rail, 20 pt thumb.</Text>
    <View style={{ flexDirection: "row", gap: 14 }}>
      {examples.map(({ label, title, detail }) => (
        <View style={{ flex: 1, height: 225, padding: 18, borderRadius: 12, backgroundColor: "#fff" }}>
          <Text style={{ color: "#0f172a", fontSize: 18 }}>{title}</Text>
          <Text style={{ color: "#475569", fontSize: 13, marginTop: 6 }}>{detail}</Text>
          <View style={{ height: 104, alignItems: "center", justifyContent: "center" }}>
            <View style={{ transform: [{ scale: 2 }] }}>
              <Slider
                defaultValue={55}
                accessibilityLabel={`${label} thumb`}
                class="w-[126px]"
                trackClass="h-[28px] justify-center"
                indicatorClass={label === "A" ? "h-[12px] rounded-full overflow-hidden" : "h-[12px] rounded-full"}
                indicatorStyle={{ backgroundColor: "#cbd5e1" }}
                rangeClass="bg-[#3b82f6]"
                rangeClipClass={label === "C" ? "rounded-full" : undefined}
                thumbClass="size-[20px] rounded-full bg-[#ea580c] focus-visible:ring-2 focus-visible:ring-[#9a3412]"
              />
            </View>
          </View>
        </View>
      ))}
    </View>
  </View>
));
