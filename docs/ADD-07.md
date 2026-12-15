



















React Admin Enterprise Modules — Deep Dive

ra-ai — AI-Powered Inputs

What it does: Provides AI-driven text completion and improvement within forms. ⁠ Users get inline suggestions as they type, reducing repetitive input.

How it works:

Relies on your dataProvider to communicate with an LLM. ⁠ You must add two new methods to your data provider:

dataProvider.getCompletion(params) — sends the current form values + input field to a completion API and returns a suggested value. ⁠

dataProvider.getImprove(params) — sends a chunk of text and returns an improved version.

<PredictiveTextInput> — Full Props:

PropTypeDefaultDescriptionsourcestring—Field name in the recorddebouncenumber1000Delay (ms) before sending a completion requestmaxSizenumber—Max completion size (tokens)metaobject—Extra params passed to the completion APImultilinebooleanfalseUse <TextArea> instead of <Input>localestring'en'Locale for the completionpromptGeneratorfunction—Custom function to build the prompt (privacy control)queryOptionsobject—react-query options for the getCompletion querystopstring[]—Tokens where generation should stoptemperaturenumber—Randomness of the responsetypestring'text''text', 'email', 'number', 'search', 'tel', 'url'

Usage:

import { PredictiveTextInput } from '@react-admin/ra-ai';

const PersonEdit = () => (
  <Edit>
    <SimpleForm>
      <TextInput source="firstName" />
      <PredictiveTextInput source="email" type="email" />
      <PredictiveTextInput source="website" type="url" />
      <PredictiveTextInput source="bio" multiline />
    </SimpleForm>
  </Edit>
);

Privacy: By default the entire form is sent to the completion API. ⁠ Use promptGenerator to restrict which fields are included:

<PredictiveTextInput
  source="bio"
  promptGenerator={({ formData, value }) => `Suggest a bio for: ${value}`}
/>

Accepting completions: Users press Tab to accept the suggestion. ⁠

ra-audit-log — Change Tracking & Timeline

What it does: Records and displays all user actions (CRUD mutations) in a timeline view. ⁠ Supports both client-side event recording and display of backend-generated audit logs. ⁠

Event record format (required fields):

{
  id: '123',
  date: '2024-01-15T10:30:00Z',
  author: 'julien',
  resource: 'posts',
  action: 'edit',
  // optional:
  record: { id: 456, title: 'Hello' },
  before: { title: 'Old title' },
  after: { title: 'Hello' },
}

Components:

ComponentPurpose<Timeline>Displays all recent changes, grouped by day. Great for dashboards.<RecordTimeline>Shows changes for a specific record. Embed in <Show> or <Edit> as an aside.<EventList>Ready-to-use <List> for the events resource, with filters and pagination pre-configured.<TimelineSkeleton>Loading placeholder for <Timeline>

<Timeline> Props:

PropTypeDescriptionrecordsarrayArray of event recordsisLoadingbooleanShow skeleton while loadingchildrenReactElementCustom group renderer (replaces <TimelineGroup>)groupLogsfunctionCustom grouping logic (logs, locale) => groupsskeletonReactNodeCustom loading element

Client-side event recording — addEventsForMutations:

import { addEventsForMutations } from '@react-admin/ra-audit-log';
import simpleRestProvider from 'ra-data-simple-rest';

const dataProvider = addEventsForMutations(
  simpleRestProvider('http://localhost:3000'),
  authProvider  // used to get the current user identity
);

This wraps your dataProvider and automatically creates an events record (via dataProvider.create('events', ...)) after every successful mutation.

Usage — Dashboard:

const Dashboard = () => {
  const { data, isPending } = useGetList('events', {
    pagination: { page: 1, perPage: 25 },
    sort: { field: 'date', order: 'desc' },
  });
  return <Timeline isLoading={isPending} records={data} />;
};

Usage — Record aside in Edit:

const ProductEdit = () => (
  <Edit aside={<RecordTimeline />}>
    <SimpleForm>
      <TextInput source="name" />
    </SimpleForm>
  </Edit>
);

ra-calendar — Event Scheduling

What it does: Integrates Full Calendar with react-admin for displaying, creating, editing, and dragging events/appointments. ⁠

Features:

Month, week, day, and list views ⁠

Drag and resize events ⁠

Whole-day events

Create an event by clicking on the calendar ⁠

Edit event title and metadata inline ⁠

Events spanning multiple days ⁠

Recurring events

Background events

Theming, locales, timezones

Resource time grid (e.g. rooms) — requires a separate Full Calendar license ⁠

Event record format (minimum):

{
  id: '123',
  title: 'Team meeting',
  start: '2024-01-15T10:00:00Z',
  end: '2024-01-15T11:00:00Z',  // optional
  allDay: false,                  // optional
  // any additional Full Calendar event fields
}

dataProvider requirement: Must support getList() with an interval filter (the calendar queries events within a time window, default 3 months: 1 month before + 2 months after the current view). ⁠

<Calendar> — Key Props:

PropTypeDescriptionCalendarPropsobjectAll Full Calendar props pass-throughgetFilterValuesFromIntervalfunctionCustom function to compute filter values from the visible date intervalconvertToEventfunctionTransform your record format to Full Calendar event format

Usage:

import { Calendar, getFilterValuesFromInterval } from '@react-admin/ra-calendar';
import { List } from 'react-admin';

const EventList = (props) => (
  <List
    {...props}
    filterDefaultValues={getFilterValuesFromInterval()}
    perPage={1000}
    pagination={false}
  >
    <Calendar />
  </List>
);

// In your App:
<Resource name="events" list={EventList} edit={EventEdit} create={EventCreate} />

Custom event format:

<Calendar
  convertToEvent={(record) => ({
    id: record.id,
    title: record.name,
    start: record.start_date,
    end: record.end_date,
  })}
  getFilterValuesFromInterval={customGetFilterValues}
/>

ra-datagrid-ag — ag-Grid Integration

What it does: Drop-in replacement for <Datagrid>/<DataTable> using ag-Grid, enabling advanced table features. ⁠

Two variants:

ComponentData StrategySupports<DatagridAG>Server-side (paginated via dataProvider)Sorting, filtering, pagination, row selection, bulk actions<DatagridAGClient>Client-side (fetches all data at once)Row grouping, pivoting, aggregation, tree data, multi-column sort, advanced filtering, range selection

<DatagridAG> Props:

PropTypeDefaultDescriptioncolumnDefsarray—ag-Grid column definitionsbulkActionButtonsReactNode<BulkDeleteButton>Bulk action buttonscellRendererstring/function/element—Custom cell renderercellEditorstring/function/element—Custom cell editor (for editable mode)defaultColDefobject—Default column definition applied to all columnsdarkThemestring'ag-theme-alpine-dark'Dark theme namegetAgGridFiltersfunction—Map react-admin filters to ag-grid filter params

Pre-set ag-Grid options (non-configurable):

pagination: false (handled by <List>) ⁠

rowSelection: { mode: 'multiRow', selectAll: 'currentPage' } ⁠

animateRows: true

getRowId: (data) => data.id

Usage with cell editors (inline editing):

import { DatagridAG } from '@react-admin/ra-datagrid-ag';

const CommentList = () => {
  const columnDefs = [
    { field: 'id', editable: false },
    { field: 'author.name' },
    {
      field: 'title',
      cellEditor: <TextInput source="title" validate={required()} />,
    },
    {
      field: 'created_at',
      cellRenderer: <DateField source="created_at" />,
      cellEditor: <DateInput source="created_at" validate={required()} />,
    },
    {
      field: 'views',
      cellEditor: <NumberInput source="views" validate={minValue(5)} />,
    },
  ];
  return (
    <List>
      <DatagridAG columnDefs={columnDefs} />
    </List>
  );
};

Enterprise ag-Grid features (require ag-Grid Enterprise license):

Row Grouping, Pivoting, Aggregation, Tree Data, Master-Detail views, Range Selection, Excel Export, Status Bar, Context Menu ⁠

ra-rbac — Role-Based Access Control

What it does: Fine-grained permission management extending authProvider.canAccess(). ⁠ Supports roles, field-level permissions, record-level permissions, and deny rules. ⁠

Permission format:

{
  action: 'list' | 'show' | 'create' | 'edit' | 'delete' | 'export' | 'read' | 'write' | '*',
  resource: 'posts' | 'posts.title' | 'posts.*' | '*',
  record: { id: 123 }  // optional, for record-level permissions
  type: 'deny'  // optional, to explicitly deny
}

Actions:

Page-level: list, show, create, edit, delete, export ⁠

Field-level: read, write (with resource: 'posts.title')

Wildcard: * (allow everything) ⁠

authProvider changes:

const authProvider = {
  // ...
  canAccess: ({ resource, action, record }) => {
    const permissions = JSON.parse(localStorage.getItem('permissions'));
    return canAccessWithPermissions({ permissions, resource, action, record });
  },
  getPermissions: () => Promise.resolve({
    permissions: [
      { action: ['read', 'write'], resource: 'users', record: { id: '123' } },
    ],
    roles: ['reader'],
  }),
  getRoles: () => Promise.resolve({
    admin: [{ action: '*', resource: '*' }],
    reader: [{ action: 'read', resource: '*' }],
    accountant: [
      { action: ['list', 'show'], resource: 'products' },
      { action: 'read', resource: 'products.*' },
      { type: 'deny', action: 'read', resource: 'products.description' },
    ],
  }),
};

Key behaviors:

Deny rules are evaluated first, regardless of order. ⁠

While permissions are loading, restricted components are not rendered (deny by default). ⁠

Roles are resolved into their permission arrays automatically. ⁠

<IfCanAccess> component:

PropTypeDescriptionactionstringRequired. The action to checkresourcestringFalls back to current resource contextrecordobjectFor record-level permission checksfallbackReactNodeWhat to render when denied (default: null)

import { IfCanAccess } from '@react-admin/ra-rbac';
import { Toolbar, DeleteButton, EditButton } from 'react-admin';

const CompanyToolbar = () => (
  <Toolbar>
    <IfCanAccess action="edit">
      <EditButton />
    </IfCanAccess>
    <IfCanAccess action="delete">
      <DeleteButton />
    </IfCanAccess>
  </Toolbar>
);

// Full page protection:
<IfCanAccess action="create" fallback={<Navigate to="/access-denied" />}>
  <Create>...</Create>
</IfCanAccess>

useCanAccess() hook:

const canAccess = useCanAccess();
if (canAccess({ action: 'delete', resource: 'posts' })) { /* ... */ }

Field-level hiding: Wrap fields in <IfCanAccess action="read" resource="posts.description"> to hide them from users without read permission on that specific field.

ra-realtime — Live Updates & Locking

What it does: Real-time notifications, auto-refresh on remote changes, and content locking to prevent concurrent edits.

dataProvider extensions (7 new methods):

MethodPurposesubscribe(topic, callback)Subscribe to a topic (e.g. 'posts', 'lock/posts/123')unsubscribe(topic, callback)Unsubscribepublish(topic, event)Publish an event (optional, often server-side)lock(resource, { id, identity, meta })Acquire a lock on a recordunlock(resource, { id, identity, meta })Release a lockgetLock(resource, { id, meta })Get the current lock for a recordgetLocks(resource, { meta })Get all locks for a resource

Lock object format:

{
  identity: 'julien',  // who holds the lock
  // optional:
  createdAt: '2024-01-15T10:00:00Z',
}

Lock hooks:

HookPurposeuseLock(resource, { id, identity, meta })Low-level: returns [lockCallback, mutationState]useUnlock(resource, { id, identity, meta })Low-level: returns [unlockCallback, mutationState]useGetLock(resource, { id, meta })Get current lock (one-time fetch)useGetLockLive(resource, { id, meta })Get current lock + subscribe to live updates on lock/[resource]/[id]useGetLocks(resource, { meta })Get all locks for a resourceuseGetLocksLive(resource, { meta })Get all locks + live updates on lock/[resource]useLockOnMount({ resource, id, identity, meta })Auto-lock on component mount, auto-unlock on unmountuseLockOnCall({ resource, id, identity, meta })Lock on demand (e.g. button click), unlock on unmount

<LockStatus> component props:

PropTypeDescriptionididentifierRecord id (defaults to RecordContext)metaobjectForwarded to lock/unlock/getLock callslockMutationOptionsobjectreact-query mutation options for lockunlockMutationOptionsobjectreact-query mutation options for unlock

Example — Disabling a form when another user has the lock:

import { useGetLockLive, useLockOnCall } from '@react-admin/ra-realtime';
import { useRecordContext, useGetIdentity, useCreate } from 'react-admin';

const NewMessageForm = () => {
  const record = useRecordContext();
  const { data: lock } = useGetLockLive('tickets', { id: record.id });
  const { identity } = useGetIdentity();
  const isFormDisabled = lock && lock.identity !== identity?.id;
  const [doLock] = useLockOnCall({ resource: 'tickets' });

  return (
    <SimpleForm disabled={isFormDisabled} onSubmit={(values) => { doLock(); /* ... */ }}>
      <TextInput source="message" />
    </SimpleForm>
  );
};

addLocksMethodsBasedOnALockResource — convenience function that translates lock API calls into CRUD calls on a locks resource:

import { addLocksMethodsBasedOnALockResource } from '@react-admin/ra-realtime';

const dataProviderWithLocks = addLocksMethodsBasedOnALockResource(dataProvider);

Pub/Sub for live updates:

Subscribe to a topic (e.g. 'posts') to receive notifications when records change.

Use useLiveNotification() or custom subscription logic to trigger refetch on the current list.

ra-form-layout — Advanced Form Layouts

What it does: Provides form layout components not available in the open-source edition.

ComponentDescriptionKey Props<AccordionForm>Collapsible sections for long formsdefaultOpen (which accordions are open by default)<WizardForm>Step-by-step form with navigationChildren are <WizardForm.Step label="..."><AutoSaveForm>Auto-saves on an intervaldebounce (ms), disabled<EditDialog>Edit in a modal dialogStandard Edit props

<WizardForm> usage:

import { WizardForm } from '@react-admin/ra-form-layout';

const PostCreate = () => (
  <Create>
    <WizardForm>
      <WizardForm.Step label="Details">
        <TextInput source="title" />
        <TextInput source="subtitle" />
      </WizardForm.Step>
      <WizardForm.Step label="Content">
        <RichTextInput source="body" />
      </WizardForm.Step>
      <WizardForm.Step label="Publishing">
        <DateInput source="published_at" />
        <BooleanInput source="is_published" />
      </WizardForm.Step>
    </WizardForm>
  </Create>
);

<AutoSaveForm> usage:

import { AutoSaveForm } from '@react-admin/ra-form-layout';

const PostEdit = () => (
  <Edit>
    <AutoSaveForm debounce={2000}>
      <TextInput source="title" />
      <RichTextInput source="body" />
    </AutoSaveForm>
  </Edit>
);

ra-tree — Hierarchical Data

What it does: Display, edit, and rearrange tree structures (categories, directories, org charts) with drag-and-drop reordering and lazy loading.

Features:

Tree view with expand/collapse

Drag-and-drop reordering

Lazy loading of children

Inline editing of nodes

Create/delete nodes

Configuration: Specify the tree shape (e.g. parent_id field, nested sets, or closure tables). The component renders a <TreeView> that can be used as a child of <List>. ⁠

import { TreeView } from '@react-admin/ra-tree';

const CategoryList = () => (
  <List>
    <TreeView source="name" parentSource="parent_id" />
  </List>
);

ra-search — Global Search Omnibox

What it does: A global search bar (Omnibox) in the top bar that searches across all resources using an external search engine.

Configuration: Pass a search provider that implements a search(query) method. Supports Algolia, Meilisearch, Elasticsearch, or any custom backend.

import { Omnibox } from '@react-admin/ra-search';

// In your TopBar:
<TopBar>
  <Omnibox searchProvider={mySearchProvider} />
</TopBar>

The Omnibox shows results grouped by resource, with links to the relevant record's Show page.

ra-tour — Guided Tours

What it does: Step-by-step onboarding tours with tooltips pointing to specific UI elements.

Configuration:

Define an array of tour steps, each with a CSS selector targeting a DOM element and a tooltip message.

Wrap the app in <TourProvider tours={myTours}>.

Trigger tours programmatically or automatically on first visit.

Supports Material UI skin and i18n translation.

import { TourProvider } from '@react-admin/ra-tour';

const myTours = [{
  name: 'onboarding',
  steps: [
    { selector: '.menu-item[data-resource="posts"]', content: 'Here you can manage posts' },
    { selector: '.list-toolbar .create-button', content: 'Click to create a new post' },
  ],
}];

const App = () => (
  <Admin dataProvider={dataProvider}>
    <TourProvider tours={myTours}>
      {/* resources */}
    </TourProvider>
  </Admin>
);

ra-json-schema-form — Schema-Driven Forms

What it does: Auto-generates react-admin forms from a JSON Schema definition. Useful for dynamic forms where the structure is defined at runtime (e.g. from an API).

Usage:

import { JsonSchemaForm } from '@react-admin/ra-json-schema-form';

const schema = {
  type: 'object',
  properties: {
    name: { type: 'string', title: 'Name' },
    age: { type: 'number', title: 'Age', minimum: 0 },
    email: { type: 'string', format: 'email', title: 'Email' },
  },
  required: ['name', 'email'],
};

const DynamicEdit = () => (
  <Edit>
    <JsonSchemaForm schema={schema} />
  </Edit>
);

The form is generated with appropriate inputs (<TextInput> for strings, <NumberInput> for numbers, etc.) and validation rules derived from the schema.

ra-markdown — Markdown Editing

What it does: WYSIWYG Markdown editor and rendered Markdown field.

ComponentUse inDescription<MarkdownInput>Edit / CreateRich Markdown editor with formatting toolbar<MarkdownField>ShowRenders Markdown as formatted HTML

const PostEdit = () => (
  <Edit>
    <SimpleForm>
      <TextInput source="title" />
      <MarkdownInput source="body" />
    </SimpleForm>
  </Edit>
);

const PostShow = () => (
  <Show>
    <SimpleShowLayout>
      <TextField source="title" />
      <MarkdownField source="body" />
    </SimpleShowLayout>
  </Show>
);

ra-navigation — Advanced Navigation

What it does: Alternative menu layouts and deep navigation for complex admin hierarchies.

Features:

Tree menu (nested resources)

Flat menu

Accordion menu

Smart breadcrumbs for deep hierarchies

Deep navigation hooks

import { TreeMenu } from '@react-admin/ra-navigation';

const App = () => (
  <Admin dataProvider={dataProvider}>
    <TreeMenu />  {/* replaces default <Menu> */}
    {/* resources */}
  </Admin>
);

ra-relationships — Relationship Management

What it does: Visualize and edit many-to-many relationships, join tables, and complex FK graphs.

Components:

<RelationshipsField> — display related records in a Show page

<RelationshipsInput> — manage relationships in an Edit form (add/remove related records)

ra-editable-datagrid — Inline Grid Editing

What it does: Edit records directly in the list view without navigating to the Edit page. Each cell becomes an editable input.

Configuration: Specify which columns are editable and their input types. Works as a drop-in replacement for <Datagrid>. ⁠

import { EditableDatagrid } from '@react-admin/ra-editable-datagrid';

const PostList = () => (
  <List>
    <EditableDatagrid>
      <TextField source="id" />
      <EditableTextField source="title" />
      <EditableNumberField source="views" />
      <EditableBooleanField source="is_published" />
    </EditableDatagrid>
  </List>
);

Changes are saved per-row (or in bulk) via the dataProvider.

ra-enterprise — All-in-One Bundle

What it does: A single package that replaces default react-admin components with all Enterprise modules at once. Minimal configuration needed.

import { Admin } from 'react-admin';
import '@react-admin/ra-enterprise';  // activates all EE components

const App = () => (
  <Admin dataProvider={dataProvider} authProvider={authProvider}>
    {/* all EE features active by default */}
  </Admin>
);

This is the quickest way to adopt the Enterprise Edition without individually importing each module.