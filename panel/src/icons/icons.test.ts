import { deviceIcon, entityIcon } from "./entityIcon";
import { ICON_NAMES } from "./names";

describe("icons", () => {
  it("lists exactly the files in public/icons", () => {
    const files = Object.keys(import.meta.glob("/public/icons/*.svg"));
    const names = files.map((f) => f.replace(/^.*\/(.+)\.svg$/, "$1"));
    expect(names.sort()).toEqual([...ICON_NAMES].sort());
  });

  it.each([
    ["contact", true, "door-closed"],
    ["contact", false, "door-open"],
    ["contact", undefined, "contact-sensor"],
    ["contact_open", 1, "door-open"],
    ["contact_open", 0, "door-closed"],
    ["contact_open", undefined, "contact-sensor"],
    ["opened", true, "door-open"],
    ["opened", false, "contact-sensor"],
    ["water_leak", false, "leak"],
    ["smoke", false, "smoke"],
    ["state", "open", "door-open"],
    ["state", "ON", null],
    ["switch", true, "light"],
    ["battery", 80, "battery"],
    ["battery", 12, "battery-low"],
    ["battery_ok", 0, "battery-low"],
    ["battery_ok", 1, "battery"],
    ["battery_ok", undefined, "battery"],
    ["pressure", 1013, null],
    ["cloud_cover", 100, null], // the kit's "cloud" is an upload symbol
    ["wind_speed", 6.2, "airflow"],
  ])("maps %s=%s to %s", (key, value, icon) => {
    expect(entityIcon(key, value)).toBe(icon);
  });

  it("picks the device icon from its telling entity", () => {
    expect(deviceIcon([], { battery: { value: 90 }, contact: { value: false } })).toBe("door-open");
    expect(deviceIcon(["battery", "motion"])).toBe("motion");
    expect(deviceIcon(["humidity", "temperature"])).toBe("temperature");
    expect(deviceIcon(["humidity"])).toBe("humidity");
    expect(deviceIcon(["cloud_cover", "temperature", "wind_speed"])).toBe("temperature");
    expect(deviceIcon(["battery"])).toBe("devices");
  });
});
