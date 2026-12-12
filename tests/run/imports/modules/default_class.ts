export default class {
  constructor(public name: string) {}
  greet(): string {
    return "hi " + this.name;
  }
}
