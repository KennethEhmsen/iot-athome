import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { listDevices, type Device } from "../api/devices";
import {
  getRoomLight,
  listRooms,
  putRoomLight,
  setDeviceRooms,
  type RoomLightConfig,
  type RoomLightStatus,
} from "../api/rooms";
import { openStream, type StreamEvent } from "../api/stream";
import Room from "./Room";

vi.mock("../api/devices", () => ({ listDevices: vi.fn() }));
vi.mock("../api/rooms", () => ({
  listRooms: vi.fn(),
  getRoomLight: vi.fn(),
  putRoomLight: vi.fn(),
  setDeviceRooms: vi.fn(),
}));
vi.mock("../useAdmin", () => ({ useAdmin: () => true }));
vi.mock("../api/house", () => ({
  getHouse: vi.fn().mockResolvedValue({ mode: "home", scenes: [], undo: null }),
}));
vi.mock("../api/stream", async (original) => ({
  ...(await original<typeof import("../api/stream")>()),
  openStream: vi.fn(),
}));

const device = (external_id: string, rooms: string[]): Device => ({
  id: `id-${external_id}`,
  integration: "zigbee2mqtt",
  external_id,
  manufacturer: "",
  model: "",
  label: external_id,
  rooms,
  capabilities: [],
  trust_level: "user_added",
  last_seen: "",
});

const MOTION = "device.zigbee2mqtt.sensor.occupancy.state";
const config: RoomLightConfig = { occupied_by: [MOTION], lights: ["zigbee2mqtt/lamp"] };
const status: RoomLightStatus = {
  phase: "empty",
  since: "2026-12-30T12:00:00Z",
  occupied: false,
  dark: true,
  light_on: false,
  off_at: null,
  silent: [],
};

async function show() {
  let emit: (e: StreamEvent) => void = () => {};
  vi.mocked(openStream).mockReturnValue({
    close: () => {},
    onStatus: () => {},
    onEvent: (fn) => {
      emit = fn;
    },
  });
  render(
    <MemoryRouter initialEntries={["/rooms/hall"]}>
      <Routes>
        <Route path="/rooms/:id" element={<Room />} />
      </Routes>
    </MemoryRouter>,
  );
  await screen.findByRole("heading", { name: "Hall" });
  act(() => {
    for (const [subject, value] of [
      [MOTION, false],
      ["device.zigbee2mqtt.lamp.switch.state", false],
      ["device.zigbee2mqtt.elsewhere.switch.state", true],
    ] as const) {
      emit({ subject, iot_type: "iot.device.v1.EntityState", value });
    }
  });
}

describe("Room", () => {
  beforeEach(() => {
    vi.mocked(listRooms).mockResolvedValue([{ id: "hall", name: "Hall", icon: "door" }]);
    vi.mocked(listDevices).mockResolvedValue([
      device("sensor", ["hall"]),
      device("lamp", ["hall"]),
      device("elsewhere", ["attic"]),
    ]);
    vi.mocked(getRoomLight).mockResolvedValue({ config: null, status: null });
    vi.mocked(putRoomLight).mockReset();
  });

  it("sets up automatic light from the room's own devices", async () => {
    vi.mocked(putRoomLight).mockResolvedValue({ config, status });
    await show();
    fireEvent.click(await screen.findByRole("button", { name: "Set up" }));
    const form = screen.getByRole("button", { name: "Save" }).closest("form")!;
    expect(within(form).queryByLabelText("elsewhere")).toBeNull();

    fireEvent.click(within(form).getByLabelText("sensor (occupancy)"));
    fireEvent.submit(form);
    expect(within(form).getByRole("status")).toHaveTextContent("Choose at least one light.");
    expect(putRoomLight).not.toHaveBeenCalled();

    fireEvent.click(within(form).getByLabelText("lamp"));
    fireEvent.change(within(form).getByLabelText("Off when empty for (minutes)"), {
      target: { value: "2.5" },
    });
    fireEvent.submit(form);
    expect(await screen.findByText(/Waiting for someone/)).toBeInTheDocument();
    expect(putRoomLight).toHaveBeenCalledWith(
      "hall",
      expect.objectContaining({ ...config, off_after: "150s", dim_before_off: "30s" }),
    );
  });

  it("keeps settings the form doesn't change, and the values of the right row", async () => {
    const levels = [
      { from: "06:30", brightness: 80 },
      { from: "22:30", brightness: 15 },
    ];
    const byHand = { ...config, off_after: "1h30m", dim_before_off: "10s", levels };
    vi.mocked(getRoomLight).mockResolvedValue({ config: byHand, status });
    vi.mocked(putRoomLight).mockResolvedValue({ config: byHand, status });
    await show();
    fireEvent.click(await screen.findByRole("button", { name: "Change" }));
    expect(screen.getByLabelText("Off when empty for (minutes)")).toHaveValue(90);
    fireEvent.click(screen.getByRole("button", { name: "Remove brightness from 06:30" }));
    expect(screen.getByLabelText("Percent")).toHaveValue(15);
    fireEvent.submit(screen.getByRole("button", { name: "Save" }).closest("form")!);
    await screen.findByRole("button", { name: "Change" });
    expect(putRoomLight).toHaveBeenCalledWith(
      "hall",
      expect.objectContaining({ off_after: "1h30m", dim_before_off: "10s", levels: [levels[1]] }),
    );
  });

  it.each<[Partial<RoomLightStatus>, RegExp]>([
    [{ phase: "manual", light_on: false }, /Turned off by someone/],
    [{ dark: null }, /Can't tell whether it is dark/],
    [{ dark: false, occupied: true }, /light enough/],
    [{ silent: ["zigbee2mqtt/lamp"] }, /No answer from lamp/],
  ])("says why the light is as it is: %o", async (part, text) => {
    vi.mocked(getRoomLight).mockResolvedValue({ config, status: { ...status, ...part } });
    await show();
    expect(await screen.findByText(text)).toBeInTheDocument();
  });

  it("adds a device to the room and keeps its other rooms", async () => {
    vi.mocked(setDeviceRooms).mockResolvedValue(device("elsewhere", ["attic", "hall"]));
    await show();
    fireEvent.click(screen.getByLabelText(/^elsewhere/));
    expect(await screen.findByRole("switch", { name: "elsewhere" })).toBeInTheDocument();
    expect(setDeviceRooms).toHaveBeenCalledWith("id-elsewhere", ["attic", "hall"]);
  });
});
