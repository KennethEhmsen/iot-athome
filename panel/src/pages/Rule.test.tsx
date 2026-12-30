import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { listDevices } from "../api/devices";
import {
  listRules,
  listTraces,
  saveRule,
  setRuleEnabled,
  tryRule,
  type Rule as RuleInfo,
  type TriedRule,
} from "../api/rules";
import { openStream, type StreamEvent } from "../api/stream";
import { useAdmin } from "../useAdmin";
import Rule from "./Rule";
import Rules from "./Rules";

vi.mock("../useAdmin", () => ({ useAdmin: vi.fn() }));
vi.mock("../api/devices", () => ({ listDevices: vi.fn() }));
vi.mock("../api/house", () => ({
  getHouse: vi.fn().mockResolvedValue({ mode: "home", scenes: [], undo: null }),
}));
vi.mock("../api/rules", () => ({
  listRules: vi.fn(),
  listTraces: vi.fn(),
  saveRule: vi.fn(),
  setRuleEnabled: vi.fn(),
  tryRule: vi.fn(),
  deleteRule: vi.fn(),
}));
vi.mock("../api/stream", async (original) => ({
  ...(await original<typeof import("../api/stream")>()),
  openStream: vi.fn(),
}));

const LAMP = "device.zigbee2mqtt.lamp.switch.state";
const rule: RuleInfo = {
  id: "forgotten",
  yaml: "id: forgotten",
  version: "v1",
  error: null,
  config: {
    id: "forgotten",
    name: "Forgotten lamp",
    inputs: { lamp: LAMP },
    triggers: [{ state: "lamp", to: true, for: "2h" }],
    actions: [{ light: { target: "zigbee2mqtt/lamp", on: false } }],
  },
  status: { last: null, problems: [] },
};

async function show(path: string) {
  let emit: (e: StreamEvent) => void = () => {};
  vi.mocked(openStream).mockReturnValue({
    close: () => {},
    onStatus: () => {},
    onEvent: (fn) => {
      emit = fn;
    },
  });
  render(
    <MemoryRouter initialEntries={[path]}>
      <Routes>
        <Route path="/rules" element={<Rules />} />
        <Route path="/rules/:id" element={<Rule />} />
        <Route path="/new-rule" element={<Rule />} />
      </Routes>
    </MemoryRouter>,
  );
  // Lets the page load, so that it listens.
  await act(async () => {});
  await act(async () => {
    emit({ subject: LAMP, iot_type: "", value: true });
    emit({ subject: "device.zigbee2mqtt.lamp.brightness.state", iot_type: "", value: 40 });
  });
}

const add = (what: string, kind: string) =>
  fireEvent.change(screen.getByLabelText(what), { target: { value: kind } });

describe("Rules", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(useAdmin).mockReturnValue(true);
    vi.mocked(listRules).mockResolvedValue([rule]);
    vi.mocked(listTraces).mockResolvedValue([]);
    vi.mocked(listDevices).mockResolvedValue([
      {
        id: "1",
        integration: "zigbee2mqtt",
        external_id: "lamp",
        manufacturer: "",
        model: "",
        label: "Desk lamp",
        rooms: [],
        capabilities: [],
        trust_level: "user_added",
        last_seen: "",
      },
    ]);
  });

  it("makes a new rule from fields only", async () => {
    vi.mocked(saveRule).mockResolvedValue({ rule, notes: [] });
    await show("/new-rule");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByText("Give the rule a name.")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Forgotten lamp" } });
    add("Add a trigger", "Something changes");
    fireEvent.change(screen.getByLabelText("What"), { target: { value: LAMP } });
    fireEvent.change(screen.getByLabelText("And stays so (minutes)"), { target: { value: "120" } });
    add("Add an action", "Set a light");
    fireEvent.change(screen.getByLabelText("Turn it"), { target: { value: "off" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    // On to the page of the saved rule.
    expect(await screen.findByRole("heading", { name: "Forgotten lamp" })).toBeInTheDocument();
    expect(saveRule).toHaveBeenCalledWith(
      {
        config: {
          name: "Forgotten lamp",
          inputs: { lamp_switch: LAMP },
          triggers: [{ state: "lamp_switch", to: true, for: "2h" }],
          actions: [{ light: { target: "zigbee2mqtt/lamp", on: false } }],
        },
      },
      undefined,
    );
  });

  it("saves over the version it opened, and says when that is not the latest", async () => {
    vi.mocked(saveRule).mockRejectedValue(new Error("someone else has changed this rule"));
    await show("/rules/forgotten");
    fireEvent.click(await screen.findByRole("button", { name: "Save" }));
    expect(
      await screen.findByText("Could not save (someone else has changed this rule)"),
    ).toBeInTheDocument();
    expect(saveRule).toHaveBeenCalledWith({ config: rule.config }, rule);
  });

  it("opens a file with comments as YAML", async () => {
    vi.mocked(listRules).mockResolvedValue([{ ...rule, yaml: "id: forgotten # mine" }]);
    await show("/rules/forgotten");
    expect(await screen.findByLabelText("YAML")).toHaveValue("id: forgotten # mine");
    fireEvent.click(screen.getByRole("button", { name: "Edit as a form" }));
    expect(await screen.findByText(/can't keep the comments/)).toBeInTheDocument();
  });

  it("tests a rule and explains what it did", async () => {
    const tried: TriedRule = {
      yaml: "",
      config: rule.config!,
      notes: ["Automatic light in hall also sets zigbee2mqtt/lamp"],
      result: {
        would_run: false,
        reason: "the condition is false",
        detail: { inputs: { lamp: true }, time: "12:00", house: "home", sun_elevation: null },
        steps: [{ do: "light", target: "zigbee2mqtt/lamp", value: { on: false } }],
      },
    };
    vi.mocked(tryRule).mockResolvedValue(tried);
    vi.mocked(listTraces).mockResolvedValue([
      {
        first_at: "2026-12-30T12:00:00Z",
        last_at: "2026-12-30T12:00:00Z",
        times: 1,
        trigger: "lamp is true",
        outcome: "failed",
        reason: "not connected to the message bus",
        detail: { sent: [] },
      },
    ]);
    await show("/rules/forgotten");
    fireEvent.click(await screen.findByRole("button", { name: "Test" }));
    const result = within(await screen.findByRole("region", { name: "Test result" }));
    expect(result.getByText("the condition is false")).toBeInTheDocument();
    expect(result.getByText("Turn Desk lamp off")).toBeInTheDocument();
    expect(result.getByText("Saw: lamp true, time 12:00, house home")).toBeInTheDocument();
    expect(result.getByText(/Automatic light in hall/)).toBeInTheDocument();
    expect(screen.getByText("not connected to the message bus")).toBeInTheDocument();
  });

  it("turns a rule off from the list", async () => {
    vi.mocked(setRuleEnabled).mockResolvedValue({
      ...rule,
      config: { ...rule.config!, enabled: false },
    });
    await show("/rules");
    const box = await screen.findByRole("checkbox", { name: "Forgotten lamp is on" });
    fireEvent.click(box);
    await waitFor(() => expect(box).toBeEnabled());
    expect(box).not.toBeChecked();
    expect(setRuleEnabled).toHaveBeenCalledWith("forgotten", false);
  });

  it("lets others look but not touch", async () => {
    vi.mocked(useAdmin).mockReturnValue(false);
    await show("/rules");
    expect(await screen.findByRole("checkbox")).toBeDisabled();
    expect(screen.queryByRole("link", { name: "New rule" })).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: /Forgotten lamp/ }));
    expect(await screen.findByText("id: forgotten")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });
});
