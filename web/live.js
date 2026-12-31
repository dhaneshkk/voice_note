// Turns the sound of the microphone into 16-bit samples at 16 kHz, for the preview
registerProcessor(
  "listen",
  class extends AudioWorkletProcessor {
    constructor() {
      super();
      this.step = sampleRate / 16000;
      this.at = 0; // place of the next sample in the block that comes
      this.before = 0; // last sample of the block before
      this.out = [];
    }
    process([input]) {
      const x = input[0];
      if (!x) return true;
      for (; this.at < x.length; this.at += this.step) {
        const i = Math.floor(this.at),
          a = i ? x[i - 1] : this.before,
          v = a + (x[i] - a) * (this.at - i);
        this.out.push(Math.max(-1, Math.min(1, v)) * 32767);
      }
      this.at -= x.length;
      this.before = x[x.length - 1];
      if (this.out.length >= 3200) {
        this.port.postMessage(Int16Array.from(this.out));
        this.out = [];
      }
      return true;
    }
  },
);
