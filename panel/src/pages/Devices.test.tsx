import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { listDevices, sendSwitchCommand, sendValueCommand, type Device } from "../api/devices";
import { openStream, type StreamEvent, type StreamStatus } from "../api/stream";
import { SEND_DELAY_MS } from "../components/LightControls";
import { CONFIRM_TIMEOUT_MS } from "../components/SwitchToggle";
import Devices from "./Devices";

vi.mock("../api/devices", () => ({
  listDevices: vi.fn(),
  sendSwitchCommand: vi.fn(),
  sendValueCommand: vi.fn(),
}));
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

  describe("switch", () => {
    let report: (on: boolean) => void;
    let setStatus: (s: StreamStatus) => void;

    beforeEach(async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      vi.mocked(sendSwitchCommand).mockReset().mockResolvedValue();
      vi.mocked(listDevices).mockResolvedValue([device("01AAA", "zigbee2mqtt", "bulb")]);
      vi.mocked(openStream).mockReturnValue({
        close: () => {},
        onStatus: (fn) => {
          setStatus = (s) => act(() => fn(s));
        },
        onEvent: (fn) => {
          report = (value) =>
            act(() =>
              fn({
                subject: "device.zigbee2mqtt.bulb.switch.state",
                iot_type: "iot.device.v1.EntityState",
                value,
              }),
            );
        },
      });
      render(
        <MemoryRouter>
          <Devices />
        </MemoryRouter>,
      );
      await screen.findByText("zigbee2mqtt bulb");
      expect(screen.queryByRole("switch")).toBeNull();
      setStatus("open");
      report(false);
    });
    afterEach(() => vi.useRealTimers());

    const toggle = () => screen.getByRole("switch", { name: "zigbee2mqtt bulb" });
    const click = () =>
      act(async () => {
        fireEvent.click(toggle());
      });

    it("sends the command and changes only when the device reports back", async () => {
      await click();
      expect(sendSwitchCommand).toHaveBeenCalledExactlyOnceWith("01AAA", true);
      expect(toggle()).toBeDisabled();
      report(false); // a periodic report of the old state is no answer
      expect(toggle()).not.toBeChecked();
      expect(toggle()).toBeDisabled();

      report(true);
      expect(toggle()).toBeChecked();
      expect(toggle()).toBeEnabled();

      await click();
      expect(sendSwitchCommand).toHaveBeenLastCalledWith("01AAA", false);
    });

    it("says so when the device doesn't answer, until it does", async () => {
      await click();
      act(() => vi.advanceTimersByTime(CONFIRM_TIMEOUT_MS));
      expect(screen.getByText("No answer from the device")).toBeInTheDocument();
      expect(toggle()).toBeEnabled();
      report(true);
      expect(screen.queryByText("No answer from the device")).toBeNull();
    });

    it("says so when the command can't be sent", async () => {
      vi.mocked(sendSwitchCommand).mockRejectedValue(new Error("503"));
      await click();
      expect(screen.getByText("Could not send (503)")).toBeInTheDocument();
      expect(toggle()).toBeEnabled();
    });

    it("can't be used while the stream is down", () => {
      setStatus("closed");
      expect(toggle()).toBeDisabled();
    });
  });

  describe("light", () => {
    let report: (entity: string, value: unknown) => void;

    beforeEach(async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      vi.mocked(sendValueCommand).mockReset().mockResolvedValue();
      vi.mocked(listDevices).mockResolvedValue([device("01AAA", "zigbee2mqtt", "bulb")]);
      vi.mocked(openStream).mockReturnValue({
        close: () => {},
        onStatus: (fn) => fn("open"),
        onEvent: (fn) => {
          report = (entity, value) =>
            act(() =>
              fn({
                subject: `device.zigbee2mqtt.bulb.${entity}.state`,
                iot_type: "iot.device.v1.EntityState",
                value,
              }),
            );
        },
      });
      render(
        <MemoryRouter>
          <Devices />
        </MemoryRouter>,
      );
      await screen.findByText("zigbee2mqtt bulb");
      report("switch", true);
    });
    afterEach(() => vi.useRealTimers());

    const slider = (label: string) =>
      screen.getByRole("slider", { name: `${label}, zigbee2mqtt bulb` });
    const drag = (label: string, value: number) =>
      fireEvent.change(slider(label), { target: { value } });
    const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

    it("shows only the sliders the light has", () => {
      expect(screen.queryByRole("slider")).toBeNull();
      report("brightness", 40);
      expect(slider("Brightness")).toHaveValue("40");
      expect(screen.getAllByRole("slider")).toHaveLength(1);
      report("color", { hue: 200, saturation: 50 });
      expect(slider("Color")).toHaveValue("200");
      expect(slider("Saturation")).toHaveValue("50");
    });

    it("sends once when a drag rests, and holds the value until confirmed", async () => {
      report("brightness", 40);
      drag("Brightness", 60);
      drag("Brightness", 70);
      await wait(SEND_DELAY_MS);
      expect(sendValueCommand).toHaveBeenCalledExactlyOnceWith("01AAA", "brightness", 70);

      report("brightness", 55); // on its way there
      expect(slider("Brightness")).toHaveValue("70");
      report("brightness", 70);
      report("brightness", 30); // someone else dims it
      expect(slider("Brightness")).toHaveValue("30");
      await wait(CONFIRM_TIMEOUT_MS);
      expect(screen.queryByText("No answer from the device")).toBeNull();
    });

    it("goes back and says so when the light doesn't answer", async () => {
      report("brightness", 40);
      drag("Brightness", 70);
      await wait(SEND_DELAY_MS + CONFIRM_TIMEOUT_MS);
      expect(slider("Brightness")).toHaveValue("40");
      expect(screen.getByText("No answer from the device")).toBeInTheDocument();
    });

    it("goes back and says so when the command can't be sent", async () => {
      vi.mocked(sendValueCommand).mockRejectedValue(new Error("503"));
      report("brightness", 40);
      drag("Brightness", 70);
      await wait(SEND_DELAY_MS);
      expect(slider("Brightness")).toHaveValue("40");
      expect(screen.getByText("Could not send (503)")).toBeInTheDocument();
    });

    it("accepts the nearest colour the light can make", async () => {
      report("color", { hue: 10, saturation: 50 });
      drag("Color", 120);
      await wait(SEND_DELAY_MS);
      expect(sendValueCommand).toHaveBeenLastCalledWith("01AAA", "color", {
        hue: 120,
        saturation: 50,
      });
      report("color", { hue: 110, saturation: 60 });
      await wait(CONFIRM_TIMEOUT_MS);
      expect(slider("Color")).toHaveValue("110");
      expect(screen.queryByText("No answer from the device")).toBeNull();
    });

    it("adds colour when a hue is picked from white", async () => {
      report("color", { hue: 0, saturation: 0 });
      drag("Color", 120);
      await wait(SEND_DELAY_MS);
      expect(sendValueCommand).toHaveBeenLastCalledWith("01AAA", "color", {
        hue: 120,
        saturation: 100,
      });
    });

    it("can't be used while the light is off", () => {
      report("brightness", 40);
      report("switch", false);
      expect(slider("Brightness")).toBeDisabled();
    });
  });
});
