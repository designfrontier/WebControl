import type {
  ControlButton,
  MessageData,
  PacingStats,
  ParkPosition,
  StartupState,
  ThemePreference,
  Units,
} from "../protocol";
import type { ConnectionStatus } from "../socket/client";

export interface Point {
  x: number;
  y: number;
}

export interface MachineState {
  socket: ConnectionStatus;
  hostAddress: string | null;
  controller: { status: "unknown" | "connected" | "disconnected"; port: string | null; fakeServo: boolean };
  health: { cpuUsage: number; bufferSize: number } | null;
  /** The controller's firmware version, or null until it reports one. */
  firmwareVersion: number | null;
  /** The version as text, narrowed by fingerprint ("51.292") and with B05's decimals ("51.30"); null if unknown. */
  firmwareBuild: string | null;
  /** This WebControl's release and build commit from /api/state, or null until it loads. */
  software: { version: string; commit: string | null } | null;
  status: { uploadFlag: number; currentTool: number; positioningMode: number } | null;
  /** Whether a job is running or paused, which uploadFlag alone loses on controller pauses; probing is Rust only. */
  job: { inProgress: boolean; manualZAxisAdjust: boolean; probing: boolean };
  /** The 0-based line a planner build's Stop left, which Play asks whether to resume at; null otherwise. */
  stoppedAt: number | null;
  position:
    | (Point & {
        z: number;
        velocity: number;
        requestedVelocity: number;
        percentComplete: string;
        state: string;
        power: { left: number; right: number; z: number };
      })
    | null;
  positionError: { left: number; right: number; computed: Point | null } | null;
  homePosition: Point | null;
  gcodePosition: (Point & { z: number; line: string; lineIndex: number }) | null;
  /** The loaded gcode file's path in the library, such as "jobs/leg.nc"; null when none is loaded. */
  gcodeFile: string | null;
  units: Units | null;
  unitsZ: Units | null;
  distToMove: number | null;
  distToMoveZ: number | null;
  pauseButton: "Pause" | "Resume";
  macros: StartupState["macros"];
  alarm: string | null;
  controllerMessages: string[];
  /** The uiTheme setting, or null until the server names one. */
  theme: ThemePreference | null;
  /** The park position in mm, machine coordinates; null while none is set. */
  park: ParkPosition | null;
  /** What the control screen's four button slots hold. */
  controlButtons: ControlButton[];
  /** The line pacing and job timer as last pushed; null until the server sends them. */
  pacing: PacingStats | null;
}

export const DEFAULT_CONTROL_BUTTONS: ControlButton[] = ["park", "zAxis", "setHome", "setPark"];

/** Server commands the store folds into MachineState. */
export const STORE_COMMANDS = [
  "hostAddress",
  "connectionStatus",
  "healthMessage",
  "statusMessage",
  "positionMessage",
  "errorValueMessage",
  "homePositionMessage",
  "gcodePositionMessage",
  "gcodeFile",
  "requestedSetting",
  "controllerMessage",
  "alarm",
  "clearAlarm",
  "theme",
  "parkPosition",
  "macros",
  "controlButtons",
  "pacingStats",
] as const;
export type StoreCommand = (typeof STORE_COMMANDS)[number];

export type MachineEvent =
  | { type: "socket"; status: ConnectionStatus }
  | { type: "startup"; state: StartupState; keep?: ReadonlySet<keyof MachineState> }
  | { [C in StoreCommand]: { type: "message"; command: C; data: MessageData<C> } }[StoreCommand];

export type MachineMessage = Extract<MachineEvent, { type: "message" }>;

const SETTING_FIELDS = new Map<string, keyof MachineState>([
  ["units", "units"],
  ["unitsZ", "unitsZ"],
  ["distToMove", "distToMove"],
  ["distToMoveZ", "distToMoveZ"],
  ["pauseButtonSetting", "pauseButton"],
]);

/** The fields a push sets that a GET /api/state snapshot also carries. */
export const pushedFields = (event: MachineMessage): (keyof MachineState)[] => {
  switch (event.command) {
    case "hostAddress":
    case "gcodeFile":
    case "theme":
    case "macros":
      return [event.command];
    case "parkPosition":
      return ["park"];
    case "controlButtons":
      return ["controlButtons"];
    case "pacingStats":
      return ["pacing"];
    case "connectionStatus":
      return ["controller"];
    case "homePositionMessage":
      return ["homePosition"];
    case "healthMessage":
      return event.data.controllerFirmwareVersion === undefined ? [] : ["firmwareVersion", "firmwareBuild"];
    case "statusMessage": {
      const { jobInProgress, manualZAxisAdjust, probing } = event.data;
      return [jobInProgress, manualZAxisAdjust, probing].some((flag) => flag !== undefined) ? ["job"] : [];
    }
    case "requestedSetting": {
      const field = SETTING_FIELDS.get(event.data.setting);
      return field ? [field] : [];
    }
    default:
      return [];
  }
};

export const CONTROLLER_MESSAGE_LIMIT = 100;
/** UIProcessor sends -999999 for the computed position when forward kinematics are off. */
const NO_COMPUTED_POSITION = -999999;

export const initialMachineState: MachineState = {
  socket: "connecting",
  hostAddress: null,
  controller: { status: "unknown", port: null, fakeServo: false },
  health: null,
  firmwareVersion: null,
  firmwareBuild: null,
  software: null,
  status: null,
  job: { inProgress: false, manualZAxisAdjust: false, probing: false },
  stoppedAt: null,
  position: null,
  positionError: null,
  homePosition: null,
  gcodePosition: null,
  gcodeFile: null,
  units: null,
  unitsZ: null,
  distToMove: null,
  distToMoveZ: null,
  pauseButton: "Pause",
  macros: [],
  alarm: null,
  controllerMessages: [],
  theme: null,
  park: null,
  controlButtons: DEFAULT_CONTROL_BUTTONS,
  pacing: null,
};

const reportedVersion = (version: number) => (version > 0 ? version : null);

const asUnits = (value: unknown): Units | null => (value === "MM" || value === "INCHES" ? value : null);
const asNumber = (value: unknown) => (Number.isFinite(Number(value)) ? Number(value) : null);

const applySetting = (state: MachineState, { setting, value }: MessageData<"requestedSetting">): MachineState => {
  switch (setting) {
    case "units":
    case "unitsZ":
      return { ...state, [setting]: asUnits(value) ?? state[setting] };
    case "distToMove":
    case "distToMoveZ":
      return { ...state, [setting]: asNumber(value) ?? state[setting] };
    case "pauseButtonSetting":
      return value === "Pause" || value === "Resume" ? { ...state, pauseButton: value } : state;
    default:
      return state;
  }
};

const controllerOf = ({
  status,
  port,
  fakeServoStatus,
}: MessageData<"connectionStatus">): MachineState["controller"] => ({
  status,
  port: status === "connected" ? port : null,
  fakeServo: fakeServoStatus ?? false,
});

const applyMessage = (state: MachineState, event: MachineMessage): MachineState => {
  switch (event.command) {
    case "hostAddress":
      return { ...state, hostAddress: event.data.hostAddress };
    case "connectionStatus":
      return { ...state, controller: controllerOf(event.data) };
    case "healthMessage": {
      const { cpuUsage, bufferSize, controllerFirmwareVersion, firmwareBuild } = event.data;
      return {
        ...state,
        health: { cpuUsage, bufferSize },
        firmwareVersion:
          controllerFirmwareVersion === undefined ? state.firmwareVersion : reportedVersion(controllerFirmwareVersion),
        firmwareBuild: controllerFirmwareVersion === undefined ? state.firmwareBuild : (firmwareBuild ?? null),
      };
    }
    case "statusMessage": {
      const { uploadFlag, positioningMode, currentTool, stoppedAt, jobInProgress, manualZAxisAdjust, probing } =
        event.data;
      return {
        ...state,
        status: { uploadFlag, positioningMode, currentTool },
        stoppedAt: stoppedAt ?? null,
        job: {
          inProgress: jobInProgress ?? state.job.inProgress,
          manualZAxisAdjust: manualZAxisAdjust ?? state.job.manualZAxisAdjust,
          probing: probing ?? state.job.probing,
        },
      };
    }
    case "positionMessage": {
      const { xval, yval, zval, vel, rqvel, pcom, state: machineState, lpwr, rpwr, zpwr } = event.data;
      return {
        ...state,
        position: {
          x: xval,
          y: yval,
          z: zval,
          velocity: vel,
          requestedVelocity: rqvel,
          percentComplete: pcom,
          state: machineState,
          power: { left: lpwr, right: rpwr, z: zpwr },
        },
      };
    }
    case "errorValueMessage": {
      const { leftError, rightError, computedX, computedY, computedEnabled } = event.data;
      const computed = computedEnabled && computedX !== NO_COMPUTED_POSITION ? { x: computedX, y: computedY } : null;
      return { ...state, positionError: { left: leftError, right: rightError, computed } };
    }
    case "homePositionMessage":
      return { ...state, homePosition: { x: event.data.xval, y: event.data.yval } };
    case "gcodePositionMessage": {
      const { xval, yval, zval, gcodeLine, gcodeLineIndex } = event.data;
      return { ...state, gcodePosition: { x: xval, y: yval, z: zval, line: gcodeLine, lineIndex: gcodeLineIndex } };
    }
    case "gcodeFile":
      return { ...state, gcodeFile: event.data.file };
    case "requestedSetting":
      return applySetting(state, event.data);
    case "controllerMessage":
      return {
        ...state,
        controllerMessages: [...state.controllerMessages, event.data].slice(-CONTROLLER_MESSAGE_LIMIT),
      };
    case "alarm":
      return { ...state, alarm: event.data.message };
    case "clearAlarm":
      return state.alarm === null ? state : { ...state, alarm: null };
    case "theme":
      return { ...state, theme: event.data.theme };
    case "parkPosition":
      return { ...state, park: event.data.position };
    case "macros":
      return { ...state, macros: event.data.macros };
    case "controlButtons":
      return { ...state, controlButtons: event.data.buttons };
    case "pacingStats":
      return { ...state, pacing: event.data };
  }
};

export const machineReducer = (state: MachineState, event: MachineEvent): MachineState => {
  switch (event.type) {
    case "socket":
      if (event.status === state.socket) return state;
      return event.status === "connected"
        ? { ...state, socket: event.status }
        : { ...state, socket: event.status, controller: initialMachineState.controller, health: null };
    case "startup": {
      const {
        units,
        unitsZ,
        distToMove,
        distToMoveZ,
        homePosition,
        pauseButtonSetting,
        hostAddress,
        macros,
        connectionStatus,
        controllerFirmwareVersion,
        firmwareBuild,
        jobInProgress,
        manualZAxisAdjust,
        probing,
        version,
        commit,
        gcodeFile,
        theme,
        park,
        controlButtons,
        pacing,
      } = event.state;
      const kept = Object.fromEntries([...(event.keep ?? [])].map((field) => [field, state[field]]));
      return {
        ...state,
        job: { inProgress: jobInProgress, manualZAxisAdjust, probing },
        firmwareVersion: reportedVersion(controllerFirmwareVersion),
        firmwareBuild,
        software: version ? { version, commit: commit ?? null } : null,
        units,
        unitsZ,
        distToMove,
        distToMoveZ,
        homePosition,
        pauseButton: pauseButtonSetting,
        hostAddress,
        macros,
        gcodeFile,
        theme: theme ?? state.theme,
        park: park ?? null,
        controlButtons: controlButtons ?? state.controlButtons,
        pacing: pacing ?? state.pacing,
        controller:
          connectionStatus && state.controller.status === "unknown" ? controllerOf(connectionStatus) : state.controller,
        ...kept,
      };
    }
    case "message":
      return applyMessage(state, event);
  }
};

export type RunState = "unknown" | "idle" | "running" | "paused";

/**
 * uploadFlag is 1 while gcode streams and anything but 0 while a run is paused; a controller pause drops it to 0,
 * so a job still in progress counts as paused.
 */
export const selectRunState = (state: MachineState): RunState => {
  if (!state.status) return "unknown";
  const { uploadFlag } = state.status;
  return uploadFlag === 1 ? "running" : uploadFlag !== 0 || state.job.inProgress ? "paused" : "idle";
};

export type JobState = "Idle" | "Running" | "Paused" | "Waiting for tool change" | "Probing";

export const selectJobState = (state: MachineState): JobState | null => {
  const run = selectRunState(state);
  if (run === "unknown") return null;
  if (state.job.probing) return "Probing";
  if (state.job.manualZAxisAdjust) return "Waiting for tool change";
  return run === "running" ? "Running" : run === "paused" ? "Paused" : "Idle";
};

/** Mirrors the server's gcodeLocked(): no loading, clearing or editing gcode until the job is stopped. */
export const selectGcodeLocked = (state: MachineState) =>
  state.job.inProgress || state.job.manualZAxisAdjust || (state.status !== null && state.status.uploadFlag !== 0);

/** A G38.2 is queued or descending: the server refuses every move until it answers or Stop. */
export const selectProbing = (state: MachineState) => state.job.probing;

export interface MachineStore {
  getState(): MachineState;
  dispatch(event: MachineEvent): void;
  /**
   * Applies `event` with every other one enqueued before the next frame, notifying once, so the backlog a browser
   * delivers to a tab back from the background renders the latest state instead of replaying each sled position.
   */
  enqueue(event: MachineEvent): void;
  subscribe(listener: () => void): () => void;
}

/** Runs `flush` once, later. */
export type ScheduleFlush = (flush: () => void) => void;

const nextFrame: ScheduleFlush = (flush) => requestAnimationFrame(flush);

export const createMachineStore = (
  initial: MachineState = initialMachineState,
  schedule: ScheduleFlush = nextFrame,
): MachineStore => {
  let state = initial;
  let queued: MachineEvent[] = [];
  const listeners = new Set<() => void>();
  const apply = (events: MachineEvent[]) => {
    const next = events.reduce(machineReducer, state);
    if (next === state) return;
    state = next;
    listeners.forEach((listener) => listener());
  };
  const flush = (...after: MachineEvent[]) => {
    const events = [...queued, ...after];
    queued = [];
    apply(events);
  };
  return {
    getState: () => state,
    dispatch: (event) => flush(event),
    enqueue: (event) => {
      queued.push(event);
      if (queued.length === 1) schedule(() => flush());
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
};
