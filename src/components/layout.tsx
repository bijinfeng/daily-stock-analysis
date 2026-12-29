import { Text, View, type JSX } from "nsh";

/**
 * Page-level heading: title, optional description, and a badge or action on
 * the trailing edge. Every workspace page opens with this.
 */
export function PageHeader(props: {
  title: string;
  description?: string;
  badge?: JSX.Element;
  action?: JSX.Element;
}) {
  return (
    <View class="flex-row flex-wrap items-end justify-between gap-3">
      <View class="min-w-0 gap-1">
        <Text class="text-xl font-semibold text-foreground" role="header" accessibilityLevel={1}>
          {props.title}
        </Text>
        <If when={props.description}>
          <Text class="text-sm text-muted-foreground">{props.description}</Text>
        </If>
      </View>
      <If when={props.badge || props.action}>
        <View class="flex-row items-center gap-2">
          {props.badge}
          {props.action}
        </View>
      </If>
    </View>
  );
}

/**
 * Section heading inside a page: a second-level title with optional inline
 * meta text, description and a trailing badge/action.
 */
export function SectionHeading(props: {
  title: string;
  description?: string;
  meta?: string;
  badge?: JSX.Element;
  action?: JSX.Element;
}) {
  return (
    <View class="flex-row flex-wrap items-start justify-between gap-2">
      <View class="min-w-0 flex-1 gap-1">
        <View class="min-w-0 flex-row flex-wrap items-baseline gap-2">
          <Text class="text-base font-semibold text-foreground" role="header" accessibilityLevel={2}>
            {props.title}
          </Text>
          <If when={props.meta}>
            <Text class="truncate text-xs text-muted-foreground">{props.meta}</Text>
          </If>
        </View>
        <If when={props.description}>
          <Text class="text-sm text-muted-foreground">{props.description}</Text>
        </If>
      </View>
      <If when={props.badge || props.action}>
        <View class="flex-row items-center gap-2">
          {props.badge}
          {props.action}
        </View>
      </If>
    </View>
  );
}

