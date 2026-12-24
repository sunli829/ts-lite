import { createMenu, type Menu } from "./modules/inferred_return_lib";
function toolbar(props: { menu: Menu }): number {
  return props.menu.count();
}
console.log(toolbar({ menu: createMenu(() => 1) }));
