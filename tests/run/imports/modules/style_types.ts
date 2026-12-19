export type RecursiveArray<T> = readonly (T | RecursiveArray<T>)[];
export type StyleProp<T> = T | RecursiveArray<T | false | null | undefined> | false | null | undefined;
export interface ViewStyle { color?: string }
export interface TextStyle extends ViewStyle { size?: number }
export interface StateStyleProps<S = ViewStyle> { hoverStyle?: StyleProp<S> }
export interface CommonProps<S = ViewStyle> extends StateStyleProps<S> { id?: string }
export interface TextProps extends CommonProps<TextStyle> { style?: StyleProp<TextStyle> }
