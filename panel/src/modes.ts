import type { HouseMode } from "./api/house";
import type { IconName } from "./icons/names";

export const MODES: [HouseMode, string, IconName][] = [
  ["home", "Home", "alarm-home"],
  ["away", "Away", "alarm-away"],
  ["night", "Night", "alarm-night"],
];
