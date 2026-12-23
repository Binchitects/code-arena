// A meter of its own, with names of its own.

export class Meter {
  private value = 0;

  add(n: number): void {
    this.value += n;
  }

  readNow(): number {
    return this.value;
  }

  minutesAgo(n: number): string {
    return `meter ${n}`;
  }
}
