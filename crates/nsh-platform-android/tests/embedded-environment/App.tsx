import { effect, host, mount, platform, safeArea, View } from "nsh";

// What an app reads once as it starts, handed to the regression.
const { os, version, idiom } = platform;
host.post("platform", { os, version, idiom });

// The safe area as it changes.
effect(() => host.post("safeArea", safeArea()));

mount(() => <View />);
