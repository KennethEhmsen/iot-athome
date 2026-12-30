import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { listDevices, sendSwitchCommand, type Device } from "../api/devices";
import {
  getHouse,
  saveScene,
  setHouseMode,
  startScene,
  undoScene,
  type House,
  type Scene,
} from "../api/house";
import { listRooms } from "../api/rooms";
import { openStream, type StreamEvent } from "../api/stream";
import Home from "./Home";

vi.mock("../api/devices", () => ({ listDevices: vi.fn(), sendSwitchCommand: vi.fn() }));
vi.mock("../api/rooms", () => ({ listRooms: vi.fn() }));
vi.mock("../useAdmin", () => ({ useAdmin: () => true }));
vi.mock("../api/house", () => ({
  getHouse: vi.fn(),
  saveScene: vi.fn(),
  setHouseMode: vi.fn(),
  startScene: vi.fn(),
  undoScene: vi.fn(),
}));
vi.mock("../api/stream", async (original) => ({
  ...(await original<typeof import("../api/stream")>()),
  openStream: vi.fn(),
}));

const device = (external_id: string): Device => ({
  id: `id-${external_id}`,
  integration: "zigbee2mqtt",
  external_id,
  manufacturer: "",
  model: "",
  label: `The ${external_id}`,
  rooms: ["lounge"],
  capabilities: [],
  trust_level: "user_added",
  last_seen: "",
});

const scene = (id: string, name: string, room?: string): Scene => ({
  config: { id, name, room, lights: { "zigbee2mqtt/lamp": { on: false } } },
  status: { active: false, silent: [] },
});
const film = scene("film", "Film", "lounge");
const house: House = {
  mode: "home",
  scenes: [film, scene("bed", "Good night"), scene("old", "Old", "gone")],
  undo: null,
};

async function show() {
  let emit: (e: StreamEvent) => void = () => {};
  vi.mocked(openStream).mockReturnValue({
    close: () => {},
    onStatus: (fn) => fn("open"),
    onEvent: (fn) => {
      emit = fn;
    },
  });
  render(<Home />, { wrapper: MemoryRouter });
  await screen.findByRole("button", { name: "Film" });
  act(() => {
    for (const [entity, value] of [
      ["lamp.switch", true],
      ["lamp.brightness", 80],
      ["plug.switch", true],
    ] as const) {
      emit({
        subject: `device.zigbee2mqtt.${entity}.state`,
        iot_type: "iot.device.v1.EntityState",
        value,
      });
    }
  });
  return (e: StreamEvent) => emit(e);
}

describe("Home", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(getHouse).mockResolvedValue(house);
    vi.mocked(listRooms).mockResolvedValue([{ id: "lounge", name: "Lounge", icon: "" }]);
    vi.mocked(listDevices).mockResolvedValue([device("lamp"), device("plug")]);
  });

  it("starts a scene, names the lamp that didn't answer, and undoes it", async () => {
    vi.mocked(startScene).mockResolvedValue({
      ...house,
      scenes: [{ ...film, status: { active: true, silent: ["zigbee2mqtt/lamp"] } }],
      undo: "film",
    });
    vi.mocked(undoScene).mockResolvedValue(house);
    await show();
    fireEvent.click(screen.getByRole("button", { name: "Film" }));
    const undo = await screen.findByRole("button", { name: "Undo Film" });
    expect(startScene).toHaveBeenCalledWith("film");
    expect(screen.getByRole("button", { name: "Film" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("No answer from The lamp.")).toBeInTheDocument();
    fireEvent.click(undo);
    await vi.waitFor(() => expect(screen.queryByRole("button", { name: "Undo Film" })).toBeNull());
  });

  it("shows a room's scenes with the room, and one whose room is gone with the house", async () => {
    await show();
    const lounge = within(screen.getByRole("listitem"));
    expect(lounge.getByRole("button", { name: "Film" })).toBeInTheDocument();
    expect(lounge.queryByRole("button", { name: "Old" })).toBeNull();
    expect(screen.getByRole("button", { name: "Old" })).toBeInTheDocument();
  });

  it("moves a lamp when another screen puts it in a room", async () => {
    vi.mocked(listDevices).mockResolvedValueOnce([{ ...device("lamp"), rooms: [] }]);
    const emit = await show();
    expect(screen.getByText("No lights")).toBeInTheDocument();
    vi.mocked(listDevices).mockClear();
    act(() => {
      for (const id of ["id-lamp", "id-plug"]) {
        const subject = `device.zigbee2mqtt.${id}._device.state`;
        emit({ subject, iot_type: "iot.device.v1.Device" });
      }
    });
    expect(await screen.findByText("1 light on")).toBeInTheDocument();
    expect(listDevices).toHaveBeenCalledTimes(1);
  });

  it("changes the house mode and says so when it can't", async () => {
    vi.mocked(setHouseMode).mockResolvedValueOnce({ ...house, mode: "night" });
    await show();
    const night = screen.getByRole("button", { name: "Night" });
    fireEvent.click(night);
    await vi.waitFor(() => expect(night).toHaveAttribute("aria-pressed", "true"));

    vi.mocked(setHouseMode).mockRejectedValueOnce(new Error("offline"));
    fireEvent.click(screen.getByRole("button", { name: "Away" }));
    expect(await screen.findByText("Could not change (offline)")).toBeInTheDocument();
  });

  it("turns off lamps, but not a plug", async () => {
    await show();
    expect(screen.getByText("1 light on")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Lights off in Lounge" }));
    expect(vi.mocked(sendSwitchCommand).mock.calls).toEqual([["id-lamp", false]]);
  });

  it("saves the light as a new scene", async () => {
    vi.mocked(saveScene).mockResolvedValue(film);
    await show();
    fireEvent.click(screen.getByText("Change scenes for the whole house"));
    fireEvent.click(screen.getByRole("button", { name: "Save as a scene" }));
    const form = screen.getByRole("button", { name: "Save scene" }).closest("form")!;
    fireEvent.change(within(form).getByLabelText("Name"), { target: { value: "Party " } });
    fireEvent.click(within(form).getByRole("checkbox", { name: /plug/ }));
    fireEvent.change(within(form).getByLabelText("House"), { target: { value: "home" } });
    fireEvent.submit(form);
    await screen.findByRole("button", { name: "Save as a scene" });
    expect(saveScene).toHaveBeenCalledWith(
      expect.objectContaining({ name: "Party", house: "home" }),
      ["zigbee2mqtt/lamp"],
    );
  });

  it("renames a scene without touching its light", async () => {
    vi.mocked(saveScene).mockResolvedValue(film);
    await show();
    fireEvent.click(screen.getByRole("button", { name: "Change Good night" }));
    const name = screen.getByLabelText("Name");
    fireEvent.change(name, { target: { value: "Sleep" } });
    fireEvent.submit(name.closest("form")!);
    await screen.findByRole("button", { name: "Save as a scene" });
    expect(saveScene).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "bed",
        name: "Sleep",
        lights: { "zigbee2mqtt/lamp": { on: false } },
      }),
      [],
    );
  });
});
