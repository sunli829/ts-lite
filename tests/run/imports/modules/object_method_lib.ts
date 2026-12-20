interface Out {
  code: number;
}
export const api: { run(): Out; twice(o: Out): Out } = {
  run() {
    return { code: 3 };
  },
  twice(o) {
    return { code: o.code * 2 };
  },
};
