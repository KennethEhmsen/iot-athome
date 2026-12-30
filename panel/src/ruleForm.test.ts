import type { RuleConfig } from "./api/rules";
import { emptyRule, hasComments, missing, toConfig, toForm, type RuleForm } from "./ruleForm";

const MOTION = "device.zigbee2mqtt.hall-sensor.occupancy.state";
const LAMP = "device.zigbee2mqtt.lamp.switch.state";

describe("rule form", () => {
  it("writes a new rule", () => {
    const form: RuleForm = {
      ...emptyRule(),
      name: " Hall ",
      triggers: [
        { kind: "value", subject: MOTION, test: "is", value: false, minutes: 5 },
        { kind: "time", at: "22:30", days: ["mon"] },
        { kind: "sun", event: "sunset", minutes: -20 },
      ],
      conditions: [
        { kind: "value", subject: LAMP, op: "==", value: true },
        { kind: "time", from: "22:00", to: "06:30" },
        { kind: "expression", text: "a || b" },
      ],
      actions: [
        { kind: "light", target: "zigbee2mqtt/lamp", on: true, brightness: 20 },
        { kind: "wait", minutes: 0.5 },
        {
          kind: "require",
          conditions: [{ kind: "value", subject: MOTION, op: "==", value: false }],
        },
        { kind: "light", target: "zigbee2mqtt/lamp", on: false, brightness: null },
      ],
    };
    const time = "now.hour * 60 + now.minute";
    const config = toConfig(form);
    expect(config).toEqual({
      name: "Hall",
      inputs: { hall_sensor_occupancy: MOTION, lamp_switch: LAMP },
      triggers: [
        { state: "hall_sensor_occupancy", to: false, for: "5m" },
        { at: "22:30", days: ["mon"] },
        { sun: "sunset", offset: "-20m" },
      ],
      when: `lamp_switch.value == true && (${time} >= 1320 || ${time} < 390) && (a || b)`,
      actions: [
        { light: { target: "zigbee2mqtt/lamp", brightness: 20 } },
        { wait: "30s" },
        { require: "hall_sensor_occupancy.value == false" },
        { light: { target: "zigbee2mqtt/lamp", on: false } },
      ],
    });
    // And back, and again.
    const back = toForm(config);
    expect(back.triggers).toEqual(form.triggers);
    expect(back.conditions.slice(0, 2)).toEqual(form.conditions.slice(0, 2));
    expect(toConfig(back)).toEqual(config);
  });

  it("keeps what it has no fields for", () => {
    const rule: RuleConfig = {
      id: "fan",
      name: "",
      description: "Mine",
      enabled: false,
      inputs: {
        t: "device.a.b.c.state",
        spare: "device.a.b.d.state",
        in_text: "device.a.b.e.state",
      },
      triggers: ["device.x.y.z.state", { state: "t", above: 20, below: 25 }],
      when: "t.value > 20.5 && size(in_text.value) > 2 && payload.text == '&& (' && house.mode == 'home'",
      fire: "becomes_true",
      mode: "queued",
      idempotency: "{{trigger}}",
      actions: [{ publish: { subject: "cmd.a.b.c", payload: { action: "on" } } }],
    };
    expect(toConfig(toForm(rule))).toEqual({
      ...rule,
      // The one that nothing used is gone.
      inputs: { t: "device.a.b.c.state", in_text: "device.a.b.e.state" },
      when: rule.when!.replace("'home'", '"home"'),
    });
    expect(toForm(rule).conditions.map((c) => c.kind)).toEqual([
      "value",
      "expression",
      "expression",
      "house",
    ]);
  });

  it("leaves an either-or alone", () => {
    const when = "sun.elevation < 3 && a || b";
    const form = toForm({ triggers: [], actions: [], when });
    expect(form.conditions).toEqual([{ kind: "expression", text: when }]);
    expect(toConfig(form).when).toBe(when);
  });

  it("finds comments and what is missing", () => {
    expect(hasComments("id: a # why")).toBe(true);
    expect(hasComments("# a\nid: a")).toBe(true);
    expect(hasComments("id: a#b")).toBe(false);
    const form = emptyRule();
    expect(missing(form)).toMatch(/name/);
    form.name = "a";
    form.triggers = [{ kind: "scene", scene: "" }];
    form.actions = [{ kind: "wait", minutes: 1 }];
    expect(missing(form)).toMatch(/every line/);
  });
});
