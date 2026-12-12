export * from "./reexport_barrel";
export { default as cfgFromBarrel } from "./reexport_barrel";

const answer = 42;
export { answer as default };
