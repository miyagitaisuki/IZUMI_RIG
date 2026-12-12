// Reference WebView2 bridge for IZUMI_TALK_RUST (`ui/p2l_bridge.js`):
// - Loads `p2l.js` + `p2l_runtime.wasm` (MIT) with at most 1 active `.p2lrt` (<= 1024px atlas).
// - Handles `webglcontextlost` / `webglcontextrestored` (`EC-11`).
// - Applies 30 Hz `TalkFramePacket` updates from `tauri::ipc::Channel`.

const HAND_POSE_GROUP = "hand_variants";
const MAX_STEP_DT_SECS = 0.05;

export class IzumiLiveStage {
  /**
   * @param {HTMLCanvasElement} canvas
   * @param {(canvas, modelUrl: string) => Promise<object>} playerFactory
   * @param {{ onError?: (err: Error, phase: string) => void }} [options]
   *   `onError` is told about failures that happen in event handlers (e.g. a model that
   *   cannot be reloaded after `webglcontextrestored`), where nobody can `await` them.
   */
  constructor(canvas, playerFactory, options = {}) {
    this.canvas = canvas;
    this.playerFactory = playerFactory;
    this.onError = options.onError ?? ((err, phase) => console.error(`[IzumiLiveStage:${phase}]`, err));
    this.failed = false;
    this.player = null;
    this.activeModelUrl = null;
    this.paused = false;
    this.contextLost = false;
    this.rafId = null;
    this.lastFrameMs = null;
    this.switchEpoch = 0;
    this.lastExpression = null;
    this.lastHandPose = null;
    this.lastClipsKey = "";

    this.canvas.addEventListener("webglcontextlost", (ev) => {
      ev.preventDefault();
      this.contextLost = true;
      this.paused = true;
      if (this.rafId !== null) {
        cancelAnimationFrame(this.rafId);
        this.rafId = null;
      }
      this.lastFrameMs = null;
      this.unloadCurrentPlayer();
    });

    this.canvas.addEventListener("webglcontextrestored", () => this.restoreAfterContextLoss());
  }

  /** Reloads the active model after a WebGL context loss. Safe to call again after a failure. */
  async restoreAfterContextLoss() {
    this.contextLost = false;
    try {
      if (this.activeModelUrl) {
        await this.switchModel(this.activeModelUrl);
      }
    } catch (err) {
      // Stay paused (nothing to draw) but make the failure visible and retryable.
      this.failed = true;
      this.paused = true;
      this.onError(err instanceof Error ? err : new Error(String(err)), "restore");
      return false;
    }
    if (this.contextLost) return false;
    this.failed = false;
    this.paused = false;
    this.startLoop();
    return true;
  }

  unloadCurrentPlayer() {
    if (this.player && typeof this.player.unload === "function") {
      this.player.unload();
    }
    this.player = null;
    this.lastExpression = null;
    this.lastHandPose = null;
    this.lastClipsKey = "";
  }

  async switchModel(modelUrl) {
    const epoch = ++this.switchEpoch;
    this.unloadCurrentPlayer();
    this.activeModelUrl = modelUrl;
    let nextPlayer;
    try {
      nextPlayer = await this.playerFactory(this.canvas, modelUrl);
    } catch (err) {
      // A newer switchModel() call owns the state now; only the latest call reports failure.
      if (epoch === this.switchEpoch) this.player = null;
      throw err;
    }
    if (epoch !== this.switchEpoch || this.contextLost) {
      if (nextPlayer && typeof nextPlayer.unload === "function") {
        nextPlayer.unload();
      }
      return;
    }
    this.player = nextPlayer;
  }

  applyChannelPacket(packet) {
    if (this.paused || !this.player) return;
    this.player.setParameterOverride("ParamMouthOpenY", packet.mouth_open_y);
    this.player.setParameterOverride("ParamMouthForm", packet.mouth_form);

    if (packet.look_target === "board") {
      this.player.setParameterOverride("ParamEyeBallX", -0.6);
      this.player.setParameterOverride("ParamAngleX", -8.0);
    } else {
      this.player.setParameterOverride("ParamEyeBallX", 0.0);
      this.player.setParameterOverride("ParamAngleX", 0.0);
    }

    if (packet.expression && packet.expression !== this.lastExpression) {
      this.player.setExpression(packet.expression);
      this.lastExpression = packet.expression;
    }

    if (packet.hand_pose && packet.hand_pose !== this.lastHandPose) {
      this.player.poseShow(HAND_POSE_GROUP, packet.hand_pose);
      this.lastHandPose = packet.hand_pose;
    }

    if (Array.isArray(packet.active_clips)) {
      const clipsKey = packet.active_clips
        .map((c) => `${c.layer}:${c.clip_name}:${c.priority}`)
        .join("|");
      if (clipsKey !== this.lastClipsKey) {
        for (const clip of packet.active_clips) {
          if (typeof this.player.playLayer === "function") {
            this.player.playLayer(clip.layer, clip.clip_name, clip.priority);
          }
        }
        this.lastClipsKey = clipsKey;
      }
    }
  }

  startLoop() {
    if (this.paused || this.rafId !== null) return;
    this.lastFrameMs = null;
    const tick = (nowMs) => {
      if (this.paused) {
        this.rafId = null;
        return;
      }
      const dtSecs =
        this.lastFrameMs === null
          ? 1 / 30
          : Math.min(Math.max((nowMs - this.lastFrameMs) / 1000, 0), MAX_STEP_DT_SECS);
      this.lastFrameMs = nowMs;
      if (this.player && dtSecs > 0) {
        this.player.update(dtSecs);
        this.player.draw();
      }
      this.rafId = requestAnimationFrame(tick);
    };
    this.rafId = requestAnimationFrame(tick);
  }
}
