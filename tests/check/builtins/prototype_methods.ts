String.prototype.shout = function (this: string): string {
  return this.toUpperCase() + "!";
};
Array.prototype.second = function <T>(this: T[]): T {
  return this[1];
};
