import { mount, Text, token } from "nsh";

mount(() => <Text>{`${token("primary")} ${token("radius")}`}</Text>);
