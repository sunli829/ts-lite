// Adds tokens to `tokens_lib`'s interface (module augmentation).
import "./tokens_lib";

declare module "./tokens_lib" {
  interface Tokens {
    accent: string;
    radius: number;
  }
}
