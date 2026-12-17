// AudioWorkletProcessor for voxid browser trial mode (48 kHz, 128-frame render quantum).
// Real-time audio processing uses pre-allocated fixed-length Float32Arrays only.

class VoxidWorkletProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.source = "bundled";
    this.phase = 0.0;
    this.telemetryCounter = 0;
    this.port.onmessage = (event) => {
      if (event.data && event.data.type === "setSource") {
        this.source = event.data.source || "bundled";
      }
    };
  }

  process(inputs, outputs) {
    const output = outputs[0];
    if (!output || output.length === 0) {
      return true;
    }

    const outL = output[0];
    const outR = output[1] || output[0];
    const frames = outL.length; // WebAudio render quantum is fixed at 128 frames.

    if (this.source === "microphone" && inputs[0] && inputs[0].length > 0) {
      const inL = inputs[0][0];
      const inR = inputs[0][1] || inL;
      for (let i = 0; i < frames; i += 1) {
        outL[i] = inL[i] || 0.0;
        outR[i] = inR[i] || 0.0;
      }
    } else {
      const inc = 1.0 / 48000.0;
      const twoPi = 2.0 * Math.PI;
      for (let i = 0; i < frames; i += 1) {
        outL[i] = Math.sin(this.phase * twoPi * 220.0) * 0.15;
        outR[i] = Math.sin(this.phase * twoPi * 330.0) * 0.15;
        this.phase = (this.phase + inc) % 1.0;
      }
    }

    // Batch telemetry fallback via MessagePort when SharedArrayBuffer is unavailable.
    this.telemetryCounter += 1;
    if (this.telemetryCounter >= 4) {
      this.telemetryCounter = 0;
      let peakL = 0.0;
      let peakR = 0.0;
      for (let i = 0; i < frames; i += 1) {
        const al = Math.abs(outL[i]);
        const ar = Math.abs(outR[i]);
        if (al > peakL) peakL = al;
        if (ar > peakR) peakR = ar;
      }
      this.port.postMessage({ type: "telemetry", peakL, peakR });
    }

    return true;
  }
}

registerProcessor("voxid-worklet-processor", VoxidWorkletProcessor);
