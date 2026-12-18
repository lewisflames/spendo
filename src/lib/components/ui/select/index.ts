import { Select as SelectPrimitive } from 'bits-ui';
import Root from './select.svelte';
import Item from './select-item.svelte';
import Content from './select-content.svelte';
import Trigger from './select-trigger.svelte';

const Value = SelectPrimitive.Value;

export {
  Root,
  Item,
  Content,
  Trigger,
  Value,
  //
  Root as Select,
  Item as SelectItem,
  Content as SelectContent,
  Trigger as SelectTrigger,
  Value as SelectValue
};
