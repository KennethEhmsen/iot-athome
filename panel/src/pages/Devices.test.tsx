import { act, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { listDevices, type Device } from "../api/devices";
import { openStream, type StreamEvent } from "../api/stream";
import Devices from "./Devices";

vi.mock("../api/devices", () => ({ listDevices: vi.fn() }));
vi.mock("../api/stream", async (original) => ({
  ...(await original<typeof import("../api/stream")>()),
  openStream: vi.fn(),
}));

const device = (id: string, integration: string, external_id: string): Device => ({
  id,
  integration,
  external_id,
  manufacturer: "",
  model: "",
  label: `${integration} ${external_id}`,
  rooms: [],
  capabilities: [],
  trust_level: "user_added",
  last_seen: "",
});

describe("Devices", () => {
  it("shows live values and icon for a device published under its external id", async () => {
    let emit: (e: StreamEvent) => void = () => {};
    vi.mocked(listDevices).mockResolvedValue([
      device("01AAA", "zigbee2mqtt", "door"),
      device("01BBB", "sdr433", "door"),
    ]);
    vi.mocked(openStream).mockReturnValue({
      close: () => {},
      onStatus: () => {},
      onEvent: (fn) => {
        emit = fn;
      },
    });

    render(
      <MemoryRouter>
        <Devices />
      </MemoryRouter>,
    );
    const row = (await screen.findByText("zigbee2mqtt door")).closest("li")!;
    const other = screen.getByText("sdr433 door").closest("li")!;
    act(() =>
      emit({
        subject: "device.zigbee2mqtt.door.contact.state",
        iot_type: "iot.device.v1.EntityState",
        value: false,
      }),
    );

    expect(row).toHaveTextContent("contact: false");
    expect(row.querySelector("img")).toHaveAttribute("src", "/icons/door-open.svg");
    expect(other).not.toHaveTextContent("contact");
  });
});
